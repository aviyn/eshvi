-- eshvi-n: sessions. Neovim's part is `:mksession` (tabs, splits, files, cursors, folds,
-- the working folder); what it can't hold goes in a JSON file beside it: the Markdown
-- previews, the editor windows' sizes and the GUI's part (side bar shown, width, view,
-- expanded folders, the bottom and agent panels with the terminals' folders and the
-- agents' conversations). Older files have `agent` and `panel`
-- keys beside; they are ignored.
-- This module is the only writer of these files.
--   :EshviSession save [name] | load {name} | delete {name}   (`!`: no questions)
--   Eshvi.session.set_gui(state)   the GUI's part, pushed whenever it changes
--   gui_session { gui }            sent after a load, for the GUI to apply
-- Files: `<state>/eshvi-n/sessions/auto/<folder's name>-<hash of the folder>.{vim,json}` (the window's
-- own folder; saved as things change and on quit, restored at start; `.lock` names the Neovim that
-- saves it) and `.../named/<name>.{vim,json}`; what the terminals printed is apart, in
-- `.../terminals/` (`text_file`).
local chan, opts = ...
opts = opts or {}

_G.Eshvi = _G.Eshvi or {}
local S = {}
Eshvi.session = S

-- No `options`/`localoptions` (a plugin's options aren't frozen), no `terminal`.
local SESSIONOPTIONS = 'buffers,curdir,folds,help,tabpages,winsize'

-- The GUI's part, as it last sent it.
local gui_state = nil
-- Neovim got files on its command line: no automatic session, either way.
local started_with_files = vim.fn.argc() > 0

local function now()
  local sec, usec = vim.uv.gettimeofday()
  return sec + usec / 1e6
end

local function notify(msg, level)
  vim.notify(msg, level or vim.log.levels.INFO)
end

-- Where the files go (`g:eshvi_session_dir` is for tests), like bookmarks.json:
-- `$XDG_STATE_HOME/eshvi-n/` (default `~/.local/state/eshvi-n/`).
local function root()
  local dir = vim.g.eshvi_session_dir
  if type(dir) == 'string' and dir ~= '' then
    return dir
  end
  local base = vim.env.XDG_STATE_HOME
  if not (base and base ~= '' and vim.fn.isabsolutepath(base) == 1) then
    local home = vim.env.HOME
    base = home and home ~= '' and (home .. '/.local/state') or vim.env.APPDATA
  end
  return base and (base .. '/eshvi-n/sessions') or nil
end

local function real(path)
  return vim.uv.fs_realpath(path) or path
end

-- The folder a session is for: the window's own, which a `:cd` doesn't move (before it has one,
-- Neovim's global directory).
local function cwd()
  return real(Eshvi.workspace())
end

-- The folders that get no automatic session, and from where the latest one restores: `/`
-- and the home folder (where the Dock starts Neovim).
local is_home_or_root = Eshvi.is_home_or_root

-- (`Eshvi.write_atomic`: aside, then renamed over the real file.)
local function write_atomic(path, text)
  return Eshvi.write_atomic(path, text)
end

local function read_file(path)
  local f = io.open(path, 'rb')
  if not f then
    return nil
  end
  local text = f:read('*a')
  f:close()
  return text
end

local function read_json(path)
  local text = read_file(path)
  if not text then
    return nil
  end
  local ok, data = pcall(vim.json.decode, text)
  return ok and type(data) == 'table' and data or nil
end

local function exists(path)
  return vim.uv.fs_stat(path) ~= nil
end

-- Where a session's two files are: `base` .. '.vim' and '.json'. The name is the folder's, to
-- tell the files apart by eye. Files kept under the hash alone (older ones) are renamed
-- when first asked for.
local function auto_base(dir)
  local r = root()
  if not r then
    return nil
  end
  local hash = vim.fn.sha256(dir):sub(1, 16)
  local name = vim.fs.basename(dir):gsub('[^%w._-]', '_'):sub(1, 40)
  local base = r .. '/auto/' .. (name ~= '' and name or 'folder') .. '-' .. hash
  local old = r .. '/auto/' .. hash
  if not exists(base .. '.vim') and exists(old .. '.vim') then
    -- (The lock is dropped: the Neovim that held it, if any, is an older one.)
    os.remove(old .. '.lock')
    os.rename(old .. '.vim', base .. '.vim')
    os.rename(old .. '.json', base .. '.json')
    os.rename(r .. '/terminals/auto-' .. hash .. '.json', r .. '/terminals/auto-' .. vim.fs.basename(base) .. '.json')
  end
  return base
end

local function named_base(name)
  local r = root()
  return r and (r .. '/named/' .. name)
end

-- A name that is a file name: no folders, nothing hidden, nothing odd.
local function valid_name(name)
  name = vim.trim(name or '')
  if name == '' or #name > 120 or name:find('[/\\%c]') or name:sub(1, 1) == '.' then
    return nil
  end
  return name
end

local function default_name()
  local base = vim.fs.basename(cwd())
  return valid_name(base) or 'session'
end

-- The named sessions, newest first: { name, time }.
function S.list()
  local r = root()
  local found = {}
  local dir = r and vim.uv.fs_scandir(r .. '/named')
  while dir do
    local name, kind = vim.uv.fs_scandir_next(dir)
    if not name then
      break
    end
    local base = name:match('^(.+)%.vim$')
    if base and kind ~= 'directory' then
      local st = vim.uv.fs_stat(r .. '/named/' .. name)
      table.insert(found, { name = base, time = st and (st.mtime.sec + st.mtime.nsec / 1e9) or 0 })
    end
  end
  table.sort(found, function(a, b)
    if a.time ~= b.time then
      return a.time > b.time
    end
    return a.name < b.name
  end)
  return found
end

-- Non-floating windows of a tab page, in window number order.
local function tab_wins(tab)
  return vim.tbl_filter(function(w)
    return vim.api.nvim_win_get_config(w).relative == ''
  end, vim.api.nvim_tabpage_list_wins(tab))
end

-- Run an Ex command, saying what went wrong.
local function run(cmd)
  local ok, err = pcall(vim.cmd, cmd)
  if not ok then
    notify(tostring(err):gsub('^Vim%(%w+%):', ''), vim.log.levels.ERROR)
  end
  return ok
end

-- The windows' sizes, by tab and window number, with the screen's: { lines, columns,
-- tabs = { { { w, h }, ... }, ... } }.
local function geometry()
  local tabs = {}
  for _, tab in ipairs(vim.api.nvim_list_tabpages()) do
    local sizes = {}
    for _, w in ipairs(tab_wins(tab)) do
      table.insert(sizes, { w = vim.api.nvim_win_get_width(w), h = vim.api.nvim_win_get_height(w) })
    end
    table.insert(tabs, sizes)
  end
  return { lines = vim.o.lines, columns = vim.o.columns, tabs = tabs }
end

-- Put the sizes back, in tabs that have as many windows as then, on a
-- screen of the same size (else the layout stays as `:mksession`'s proportions made it).
-- In window order, twice: setting a window moves its neighbour's edge. Setting windows'
-- heights can leave rows to the command line: it is given back.
local function apply_geometry(geo)
  if type(geo) ~= 'table' or geo.lines ~= vim.o.lines or geo.columns ~= vim.o.columns then
    return false
  end
  local cmdheight = vim.o.cmdheight
  for ti, tab in ipairs(vim.api.nvim_list_tabpages()) do
    local sizes, wins = type(geo.tabs) == 'table' and geo.tabs[ti], tab_wins(tab)
    if type(sizes) == 'table' and #sizes == #wins then
      for _ = 1, 2 do
        for n, w in ipairs(wins) do
          local size = sizes[n]
          if tonumber(size.w) then
            pcall(vim.api.nvim_win_set_width, w, math.floor(size.w))
          end
          if tonumber(size.h) then
            pcall(vim.api.nvim_win_set_height, w, math.floor(size.h))
          end
        end
      end
    end
  end
  if vim.o.cmdheight ~= cmdheight then
    vim.o.cmdheight = cmdheight
  end
  return true
end

-- A session loaded while the screen was another size (at start the GUI's window may
-- still be settling): its sizes are put back when the screen reaches the size they were
-- saved at, if that is soon.
local waiting = 0
local function apply_geometry_soon(geo)
  if apply_geometry(geo) or type(geo) ~= 'table' then
    return
  end
  waiting = waiting + 1
  local mine = waiting
  vim.api.nvim_create_autocmd('VimResized', {
    group = vim.api.nvim_create_augroup('eshvi_session_geometry', { clear = true }),
    callback = function()
      if mine ~= waiting then
        return true
      end
      if apply_geometry(geo) then
        waiting = waiting + 1
        return true
      end
    end,
  })
  vim.defer_fn(function()
    waiting = waiting + 1
  end, 3000)
end

-- Markdown previews, from { tab, win, side } (the tab's and window's numbers): in place
-- first, then the sides, the last window in a tab first (a new window shifts the numbers
-- after it).
local function restore_previews(list)
  local tabs = vim.api.nvim_list_tabpages()
  list = vim.deepcopy(list)
  table.sort(list, function(a, b)
    if a.side ~= b.side then
      return not a.side
    end
    return a.tab == b.tab and a.win > b.win or a.tab < b.tab
  end)
  for _, p in ipairs(list) do
    local tab = tabs[p.tab]
    local win = tab and tab_wins(tab)[p.win]
    if win and vim.bo[vim.api.nvim_win_get_buf(win)].filetype == 'markdown' then
      vim.api.nvim_win_call(win, function()
        pcall(vim.cmd, p.side and 'EshviPreview side' or 'EshviPreview')
      end)
    end
  end
end

-- Everything that goes in the session, as { vim = the `.vim` text, data = the JSON's
-- table }. (The panels are the GUI's, not windows: the GUI's part of the session holds them.)
-- The side previews' scratch windows aren't in the `.vim` file. How they are left out, `how`:
--   'quit'        they are closed for the `:mksession` call
--   'restore'     the same, and put back before this returns; nothing redraws in between
--   'background'  they stay, nothing is touched (`:mksession` skips them; the sizes it writes
--                 are then those beside a preview, which only show on a screen of another size
--                 than `geometry`'s)
local function capture(how)
  -- A name with a control character would go into the `.vim` file as it is, and a
  -- newline in it would run what follows as a command when the session is loaded.
  for _, b in ipairs(vim.api.nvim_list_bufs()) do
    if vim.api.nvim_buf_get_name(b):find('%c') then
      return nil, "a buffer's name has a control character"
    end
  end
  if vim.fn.getcwd():find('%c') then
    return nil, "the folder's name has a control character"
  end
  local tabs = vim.api.nvim_list_tabpages()
  local cur_tab, cur_win, mode = vim.api.nvim_get_current_tabpage(), vim.api.nvim_get_current_win(), vim.fn.mode()
  local geo = geometry()

  local sides = {}
  for ti, tab in ipairs(tabs) do
    for _, w in ipairs(tab_wins(tab)) do
      if vim.w[w].eshvi_preview_of then
        table.insert(sides, { tab = ti, buf = vim.w[w].eshvi_preview_of, win = w })
      end
    end
  end
  if how ~= 'background' then
    for _, s in ipairs(sides) do
      pcall(vim.api.nvim_win_close, s.win, true)
    end
  end

  -- The previews, by tab and window number (counted without the side previews' windows).
  local previews, rebuild = {}, {}
  for ti, tab in ipairs(tabs) do
    local wins = vim.tbl_filter(function(w)
      return not vim.w[w].eshvi_preview_of
    end, tab_wins(tab))
    for n, w in ipairs(wins) do
      if vim.w[w].eshvi_preview then
        table.insert(previews, { tab = ti, win = n, side = false })
      end
    end
    for _, s in ipairs(sides) do
      if s.tab == ti then
        for n, w in ipairs(wins) do
          if vim.api.nvim_win_get_buf(w) == s.buf then
            table.insert(previews, { tab = ti, win = n, side = true })
            table.insert(rebuild, previews[#previews])
            break
          end
        end
      end
    end
  end

  local tmp = vim.fn.tempname() .. '.vim'
  local old_opt, old_this = vim.o.sessionoptions, vim.v.this_session
  vim.o.sessionoptions = SESSIONOPTIONS
  local mods = { silent = true, noautocmd = how == 'background' }
  local ok, err = pcall(vim.cmd, { cmd = 'mksession', bang = true, args = { tmp }, magic = { file = false, bar = false }, mods = mods })
  vim.o.sessionoptions = old_opt
  pcall(vim.api.nvim_set_vvar, 'this_session', old_this)
  local text = ok and read_file(tmp) or nil
  os.remove(tmp)
  if text and vim.o.autochdir then
    -- `:mksession` starts with a `cd` to the current file's folder: loading it would make that
    -- the global one. (The files have their whole paths under 'autochdir'.)
    local line = 'cd ' .. vim.fn.fnameescape(Eshvi.global_dir())
    text = ('\n' .. text):gsub('\ncd [^\n]*', function()
      return '\n' .. line
    end, 1):sub(2)
  end

  if how == 'restore' then
    local equal = vim.o.equalalways
    vim.o.equalalways = false
    restore_previews(rebuild)
    vim.o.equalalways = equal
    apply_geometry(geo)
    -- Back where the user was, in the mode they were in.
    if vim.api.nvim_tabpage_is_valid(cur_tab) then
      vim.api.nvim_set_current_tabpage(cur_tab)
    end
    if vim.api.nvim_win_is_valid(cur_win) then
      vim.api.nvim_set_current_win(cur_win)
    end
    if mode:sub(1, 1) == 't' and vim.bo.buftype == 'terminal' then
      vim.cmd('startinsert')
    elseif mode:sub(1, 1) ~= 'i' then
      vim.cmd('stopinsert')
    end
  end

  if not text then
    return nil, tostring(err or 'mksession wrote nothing')
  end
  return {
    vim = text,
    data = {
      version = 1,
      cwd = cwd(),
      -- (With the fraction: windows quit together are saved within the same second.)
      saved = now(),
      gui = gui_state,
      previews = previews,
      geometry = geo,
    },
  }
end

-- What the terminals printed is in a file apart, `<sessions>/terminals/<auto|named>-<name>.json`
-- (a list of { dir, text }, the JSON's terminals in their order): it can hold anything, secrets
-- too, so only the user can read it, and Time Machine leaves the folder out. It goes with its
-- session, and is written anew with each save (a closed terminal's lines are gone).
local function text_file(base)
  local kind, name = base:match('/([^/]+)/([^/]+)$')
  return root() .. '/terminals/' .. kind .. '-' .. name .. '.json'
end

-- The sessions whose lines this Neovim saved or restored: its to delete. (Another window's
-- aren't: an empty one on the same folder would delete them as it quits.)
local had_texts = {}

local function commit_texts(base, terminals)
  local file = text_file(base)
  local any = false
  for _, t in ipairs(terminals) do
    any = any or (t.text or '') ~= ''
  end
  if not any then
    os.remove(file)
    return true
  end
  local dir = vim.fs.dirname(file)
  local new = vim.fn.isdirectory(dir) == 0
  local ok, err = Eshvi.write_atomic(file, vim.json.encode(terminals), true)
  had_texts[base] = had_texts[base] or ok
  if ok and new and vim.fn.executable('/usr/bin/tmutil') == 1 then
    pcall(vim.system, { '/usr/bin/tmutil', 'addexclusion', dir }, { detach = true })
  end
  return ok, err
end

-- Turned off (`[terminal] restore_scrollback = 0`): what is there from before goes, of every
-- session.
if opts.session_text == false and root() then
  local dir = root() .. '/terminals'
  for name in vim.fs.dir(dir) do
    if name:find('%.json$') then
      os.remove(dir .. '/' .. name)
    end
  end
end

-- The saved lines, put back in the GUI's part `gui`.
local function add_texts(base, gui)
  local terminals = type(gui.panel) == 'table' and gui.panel.terminals or {}
  local texts = read_json(text_file(base)) or {}
  for i, t in ipairs(terminals) do
    local saved = texts[i]
    if type(saved) == 'table' and saved.dir == t.dir and type(saved.text) == 'string' then
      t.text = saved.text
      had_texts[base] = true
    end
  end
end

-- A session's files, `.vim` first.
local function commit(base, cap, name)
  if not base then
    return nil, 'no folder for sessions (HOME is not set)'
  end
  local data = vim.deepcopy(cap.data)
  data.name = name
  local terminals = type(data.gui) == 'table' and type(data.gui.panel) == 'table' and data.gui.panel.terminals or {}
  local ok, err = commit_texts(base, terminals)
  if not ok then
    return nil, err
  end
  for _, t in ipairs(terminals) do
    t.text = nil
  end
  ok, err = write_atomic(base .. '.vim', cap.vim)
  if not ok then
    return nil, err
  end
  ok, err = write_atomic(base .. '.json', vim.json.encode(data))
  if not ok then
    return nil, err
  end
  return true
end

-- Whether a file, a terminal or an agent is open: an empty Eshvi-n has no session worth
-- keeping.
local function has_content()
  local panel, agent = (gui_state or {}).panel or {}, (gui_state or {}).agent or {}
  if #(panel.terminals or {}) > 0 or #(agent.tabs or {}) > 0 then
    return true
  end
  for _, b in ipairs(vim.fn.getbufinfo({ buflisted = 1 })) do
    if b.name ~= '' and vim.bo[b.bufnr].buftype == '' then
      return true
    end
  end
  return false
end

-- Save the folder's automatic session (not for `/` or the home folder).
local function save_auto(cap)
  local dir = cwd()
  if is_home_or_root(dir) then
    return true
  end
  return commit(auto_base(dir), cap)
end

-- The unsaved file buffers' names.
local function modified()
  local names = {}
  for _, b in ipairs(vim.fn.getbufinfo({ bufmodified = 1 })) do
    if vim.bo[b.bufnr].buftype == '' then
      table.insert(names, b.name ~= '' and vim.fn.fnamemodify(b.name, ':~:.') or '[No Name]')
    end
  end
  return names
end

-- Save a named session (and the folder's automatic one, so the two agree).
function S.save(name)
  name = valid_name(name or default_name())
  if not name then
    return notify('EshviSession: not a usable session name', vim.log.levels.ERROR)
  end
  local cap, err = capture('restore')
  if not cap then
    return notify('EshviSession: not saved: ' .. err, vim.log.levels.ERROR)
  end
  local ok, werr = commit(named_base(name), cap, name)
  if not ok then
    return notify('EshviSession: not saved: ' .. tostring(werr), vim.log.levels.ERROR)
  end
  if opts.session_auto then
    save_auto(cap)
  end
  notify('Session "' .. name .. '" saved')
  if Eshvi.menu_update then
    Eshvi.menu_update()
  end
  return true
end

-- `vim.ui.input` for the name (the File menu).
function S.prompt_save()
  vim.ui.input({ prompt = 'Save session as: ', default = default_name() }, function(name)
    if name and vim.trim(name) ~= '' then
      S.save(name)
    end
  end)
end

-- Load the session whose files start with `base`. Refused while file buffers are modified
-- unless `discard`.
local function load(base, discard, what)
  local file = base .. '.vim'
  if vim.fn.filereadable(file) ~= 1 then
    return notify('EshviSession: no such session: ' .. what, vim.log.levels.ERROR)
  end
  local names = modified()
  if #names > 0 and not discard then
    return notify(
      'EshviSession: not loaded, these buffers are modified: ' .. table.concat(names, ', ') .. ' (:EshviSession! load discards them)',
      vim.log.levels.WARN
    )
  end
  local data = read_json(base .. '.json') or {}

  -- The buffers wiped (the session's `only` closes the windows).
  for _, w in ipairs(vim.api.nvim_list_wins()) do
    vim.w[w].eshvi_preview = nil
  end
  for _, b in ipairs(vim.api.nvim_list_bufs()) do
    if vim.api.nvim_buf_is_valid(b) and (vim.bo[b].buftype == '' or vim.bo[b].buftype == 'help') then
      pcall(vim.api.nvim_buf_delete, b, { force = true })
    end
  end
  local ok = run({ cmd = 'source', args = { file }, mods = { silent = true }, magic = { file = false, bar = false } })

  -- Previews, then the sizes (no 'equalalways' while windows are added), then the keyboard
  -- where the session had it.
  local cur_tab, cur_win = vim.api.nvim_get_current_tabpage(), vim.api.nvim_get_current_win()
  local equal = vim.o.equalalways
  vim.o.equalalways = false
  restore_previews(type(data.previews) == 'table' and data.previews or {})
  vim.o.equalalways = equal
  apply_geometry_soon(data.geometry)
  if vim.api.nvim_tabpage_is_valid(cur_tab) then
    vim.api.nvim_set_current_tabpage(cur_tab)
  end
  if vim.api.nvim_win_is_valid(cur_win) then
    vim.api.nvim_set_current_win(cur_win)
  end
  vim.cmd('stopinsert')
  -- The explorer shows the current tab's directory (a session saves each tab's `:tcd`).
  pcall(vim.api.nvim_exec_autocmds, 'TabEnter', { group = 'eshvi_explorer' })

  if type(data.gui) == 'table' then
    add_texts(base, data.gui)
    gui_state = data.gui
    vim.rpcnotify(chan, 'gui_session', { gui = data.gui })
  end
  if ok and Eshvi.menu_update then
    Eshvi.menu_update()
  end
  return ok
end

function S.load(name, discard)
  name = valid_name(name)
  if not name then
    return notify('EshviSession: not a usable session name', vim.log.levels.ERROR)
  end
  local base = named_base(name)
  -- Another folder's: its window (or a new one) loads it. A window with no folder yet takes
  -- the session's.
  local data = base and read_json(base .. '.json')
  local folder = data and type(data.cwd) == 'string' and data.cwd ~= '' and real(data.cwd)
  if folder and folder ~= cwd() and not is_home_or_root(cwd()) then
    if vim.fn.isdirectory(folder) == 0 then
      return notify('EshviSession: its folder is gone: ' .. folder, vim.log.levels.ERROR)
    end
    vim.rpcnotify(chan, 'gui_open_session', { folder = folder, name = name })
    return
  end
  if base and load(base, discard, name) then
    notify('Session "' .. name .. '" loaded')
  end
end

function S.delete(name)
  name = valid_name(name)
  local base = name and named_base(name)
  if not base or vim.fn.filereadable(base .. '.vim') ~= 1 then
    return notify('EshviSession: no such session: ' .. tostring(name), vim.log.levels.ERROR)
  end
  os.remove(base .. '.vim')
  os.remove(base .. '.json')
  os.remove(text_file(base))
  notify('Session "' .. name .. '" deleted')
  if Eshvi.menu_update then
    Eshvi.menu_update()
  end
end

-- The GUI's part (side bar shown, width, view, expanded folders), as it is now.
function S.set_gui(state)
  gui_state = type(state) == 'table' and state or nil
  S.touch()
end

-- Saving as things change (`[session] auto`), so a crash loses little: a moment after a
-- change, and not more often than `EVERY` (`g:eshvi_session_every`, in ms, is for tests).
local SOON, EVERY = 2000, 30000

-- Two Eshvi-n processes on a folder would overwrite each other's session: one saves it, the one its
-- `.lock` file names, for as long as that Neovim runs; then the next that saves.
local held = nil
local function release()
  if held then
    os.remove(held)
    held = nil
  end
end

-- Whether another Neovim than this one holds the `.lock` file.
local function held_by_other(file)
  local pid = tonumber(read_file(file) or '')
  if pid and pid ~= vim.fn.getpid() then
    -- (The name too: after a crash another program may have got the number.)
    local ok, proc = pcall(vim.api.nvim_get_proc, pid)
    return ok and type(proc) == 'table' and tostring(proc.name):find('nvim', 1, true) ~= nil
  end
  return false
end

local function own(base)
  local file = base .. '.lock'
  if held == file then
    return true
  end
  if held_by_other(file) then
    return false
  end
  release()
  if not write_atomic(file, tostring(vim.fn.getpid())) then
    return false
  end
  held = file
  return true
end

-- The session of the working folder, if it is to be saved, and this Neovim is the one to.
local function auto_target()
  local dir = cwd()
  if started_with_files or is_home_or_root(dir) then
    return nil
  end
  local base = auto_base(dir)
  if not has_content() then
    -- Nothing worth a save, and the last one stays; but not what its closed terminals printed.
    if base and had_texts[base] and own(base) then
      os.remove(text_file(base))
      had_texts[base] = nil
    end
    return nil
  end
  return base and own(base) and base or nil
end

-- What the last save in the background wrote, where; when; and the one to come.
local written, written_at, last_save, pending = nil, nil, nil, nil
-- The start's restore is over: until then there is nothing to save.
local ready = false
local warned = false

local function save_in_background()
  pending = nil
  -- (Not in the middle of a command line, a prompt or a pending operator: a moment later.)
  local mode = vim.api.nvim_get_mode()
  if mode.blocking or not mode.mode:find('^[nivVsSRt\22\19]') or mode.mode:sub(1, 2) == 'no' then
    return S.touch()
  end
  last_save = vim.uv.now()
  local base = auto_target()
  local cap = base and capture('background')
  if not cap then
    return
  end
  local data = cap.data
  local now = vim.json.encode({ cap.vim, data.gui or vim.NIL, data.previews, data.geometry }, { sort_keys = true })
  if written == now and written_at == base then
    return
  end
  local ok, err = commit(base, cap)
  if ok then
    written, written_at = now, base
  elseif not warned then
    warned = true
    notify('EshviSession: not saved: ' .. tostring(err), vim.log.levels.WARN)
  end
end

-- Something a session holds may have changed.
function S.touch()
  if not ready or pending then
    return
  end
  local every = tonumber(vim.g.eshvi_session_every) or EVERY
  local wait = math.min(SOON, every)
  if last_save then
    wait = math.max(wait, every - (vim.uv.now() - last_save))
  end
  pending = vim.defer_fn(save_in_background, wait)
end

-- The latest automatic session of a folder that is still there.
local function latest_auto()
  local r = root()
  local dir = r and vim.uv.fs_scandir(r .. '/auto')
  local best, best_time, best_cwd
  while dir do
    local name = vim.uv.fs_scandir_next(dir)
    if not name then
      break
    end
    local base = name:match('^(.+)%.json$')
    local data = base and read_json(r .. '/auto/' .. name)
    if data and type(data.cwd) == 'string' and vim.fn.isdirectory(data.cwd) == 1 then
      local time = tonumber(data.saved) or 0
      if not best_time or time > best_time then
        best, best_time, best_cwd = r .. '/auto/' .. base, time, data.cwd
      end
    end
  end
  -- (Under the new name, an older file renamed.)
  local named = best and auto_base(real(best_cwd))
  return named and exists(named .. '.vim') and named or best
end

-- A window opened on a folder with nothing open (`Eshvi.window_folder`) gets the folder's
-- automatic session, as a start in it would.
function S.restore_window()
  local dir = cwd()
  if not opts.session_auto or is_home_or_root(dir) or has_content() then
    return
  end
  local base = auto_base(dir)
  if base and vim.fn.filereadable(base .. '.vim') == 1 then
    load(base, true, 'automatic')
    own(base)
  end
end

-- At start, with no files on the command line: the folder's automatic session; from `/`
-- or the home folder (the Dock), the latest one.
local function restore_auto()
  if started_with_files or vim.fn.argc() > 0 then
    return
  end
  local dir = cwd()
  local base
  local named = valid_name(type(vim.g.eshvi_session_name) == 'string' and vim.g.eshvi_session_name or '')
  if named then
    -- (Opened for a named session of this folder: that one, not the automatic.)
    base = named_base(named)
  elseif is_home_or_root(dir) then
    -- (Started from the Dock: the latest session. Given the folder: its own, none.)
    if vim.g.eshvi_folder_given == 1 then
      return
    end
    base = latest_auto()
  else
    base = auto_base(dir)
  end
  if base and vim.fn.filereadable(base .. '.vim') == 1 then
    load(base, true, named or 'automatic')
    -- (Its keeper from now on, if no other Neovim is, of the folder it is in now.)
    dir = cwd()
    if not is_home_or_root(dir) then
      own(auto_base(dir))
    end
  end
end

-- Automatic sessions of folders that are gone go, once at start: the folder is gone and its
-- parent is not (an unmounted volume's are kept), nothing was saved in 30 days, and no
-- Neovim holds it.
local function clean_up()
  local r = root()
  local dir = r and vim.uv.fs_scandir(r .. '/auto')
  local limit = os.time() - 30 * 24 * 3600
  while dir do
    local name = vim.uv.fs_scandir_next(dir)
    if not name then
      break
    end
    local stem = name:match('^(.+)%.json$')
    local file = r .. '/auto/' .. name
    local st = stem and vim.uv.fs_stat(file)
    local data = st and st.mtime.sec < limit and read_json(file)
    local gone = data and type(data.cwd) == 'string' and data.cwd ~= '' and vim.fn.isdirectory(data.cwd) == 0
    local base = r .. '/auto/' .. (stem or '')
    if gone and vim.fn.isdirectory(vim.fs.dirname(data.cwd)) == 1 and held ~= base .. '.lock' and not held_by_other(base .. '.lock') then
      for _, ext in ipairs({ '.vim', '.json', '.lock' }) do
        os.remove(base .. ext)
      end
      os.remove(text_file(base))
    end
  end
end

-- Where the Open Recent folders start from (File › Open Recent › Clear Recently Opened).
local function cleared_file()
  return root() .. '/recent-cleared'
end

-- The folders File › Open Recent lists: those of the newest automatic sessions that are still
-- there, up to `limit`, not `exclude` (a list of paths), and saved after the list was cleared.
function S.recent_folders(limit, exclude)
  local r = root()
  local dir = r and vim.uv.fs_scandir(r .. '/auto')
  local cleared = tonumber(read_file(cleared_file()) or '') or 0
  local found = {}
  while dir do
    local name = vim.uv.fs_scandir_next(dir)
    if not name then
      break
    end
    local st = name:match('%.json$') and vim.uv.fs_stat(r .. '/auto/' .. name)
    local time = st and (st.mtime.sec + st.mtime.nsec / 1e9)
    if time and time > cleared then
      table.insert(found, { file = r .. '/auto/' .. name, time = time })
    end
  end
  table.sort(found, function(a, b)
    return a.time > b.time
  end)
  local skip, out = {}, {}
  for _, p in ipairs(exclude or {}) do
    skip[real(p)] = true
  end
  for _, f in ipairs(found) do
    if #out >= limit then
      break
    end
    local data = read_json(f.file)
    local folder = data and type(data.cwd) == 'string' and data.cwd
    if folder and vim.fn.isdirectory(folder) == 1 and not skip[real(folder)] then
      skip[real(folder)] = true
      table.insert(out, folder)
    end
  end
  return out
end

-- Only sessions saved from now on are listed as recent folders. (Nothing is deleted.)
function S.clear_recent_folders()
  if root() then
    write_atomic(cleared_file(), string.format('%.6f', now()))
  end
end

-- Saved on quit, for the working folder.
local function save_on_quit()
  if auto_target() then
    local cap = capture('quit')
    if cap then
      save_auto(cap)
    end
  end
  release()
end

-- The start: the restore, then saving as things change.
local function begin()
  restore_auto()
  pcall(clean_up)
  ready = true
  vim.api.nvim_create_autocmd({
    'BufWinEnter', 'BufDelete', 'BufWritePost', 'WinNew', 'WinClosed', 'WinResized', 'TabNew', 'TabClosed', 'DirChanged',
    -- (Where the cursor rests.)
    'CursorHold', 'InsertLeave',
  }, {
    group = vim.api.nvim_create_augroup('eshvi_session_touch', { clear = true }),
    callback = function()
      S.touch()
    end,
  })
  S.touch()
end

-- Called when everything is loaded (`[session] auto`).
function S.start()
  if not opts.session_auto then
    return
  end
  vim.api.nvim_create_autocmd('VimLeavePre', {
    group = vim.api.nvim_create_augroup('eshvi_session', { clear = true }),
    callback = function()
      pcall(save_on_quit)
    end,
  })
  if vim.v.vim_did_enter == 1 then
    vim.schedule(begin)
  else
    vim.api.nvim_create_autocmd('VimEnter', {
      once = true,
      callback = function()
        vim.schedule(begin)
      end,
    })
  end
end

local subcommands = { 'save', 'load', 'delete' }
vim.api.nvim_create_user_command('EshviSession', function(o)
  local sub, name = o.fargs[1], vim.trim(o.args:sub(#(o.fargs[1] or '') + 1))
  if sub == 'save' then
    S.save(name ~= '' and name or nil)
  elseif sub == 'load' then
    S.load(name, o.bang)
  elseif sub == 'delete' then
    S.delete(name)
  else
    notify('EshviSession: save [name], load {name} or delete {name}', vim.log.levels.ERROR)
  end
end, {
  nargs = '+',
  bang = true,
  complete = function(_, line)
    local words = vim.split(line, '%s+', { trimempty = false })
    if #words <= 2 then
      return subcommands
    end
    return vim.tbl_map(function(s)
      return s.name
    end, S.list())
  end,
  desc = 'eshvi: save, load or delete a named session',
})
