-- :Align puts the "=" of lines below each other, and :Align : (or any other text) that. It is
-- for the lines it is given (:'<,'>Align) or else for the paragraph that the cursor is in.
-- gA and a motion does the same for "=": gAip, or gA for what is selected.
--
-- It comes with Eshvi, which has it also without this file; a file of this name in the folder
-- plugins beside init.lua is used instead. plugin.disable("align") in init.lua leaves it out.

-- Where `sign` is in `line`, if it is there. "=" isn't "==" or "<=".
local function place(line, sign)
  local from = 1
  while true do
    local first, last = line:find(sign, from, true)
    if not first then return nil end
    local around = line:sub(first - 1, first - 1) .. line:sub(last + 1, last + 1)
    if sign ~= "=" or first == 1 or not around:find("[=<>!~]") then return first end
    -- (Past all of it.)
    from = last + 1
    while line:sub(from, from) == "=" do from = from + 1 end
  end
end

local function align(ed, first, last, sign)
  local lines = ed.lines(first, last)
  local parts, widest = {}, 0
  for i, line in ipairs(lines) do
    local at = place(line, sign)
    if at then
      local before = line:sub(1, at - 1):gsub("%s+$", "")
      parts[i] = { before, line:sub(at) }
      -- (Characters, not bytes.)
      widest = math.max(widest, utf8.len(before) or #before)
    end
  end
  for i, part in pairs(parts) do
    local width = utf8.len(part[1]) or #part[1]
    lines[i] = part[1] .. (" "):rep(widest - width + 1) .. part[2]
  end
  ed.set_lines(first, last, lines)
end

command("Align", { range = "line", desc = "Put the same sign of each line below the others" }, function(ed, args)
  local first, last = args.first, args.last
  if first == last then
    -- (One line has nothing to be aligned with.)
    while first > 1 and ed.line(first - 1):match("%S") do first = first - 1 end
    while last < ed.line_count() and ed.line(last + 1):match("%S") do last = last + 1 end
  end
  align(ed, first, last, args.text ~= "" and args.text or "=")
end)

operator("gA", function(ed, range)
  align(ed, range.first, range.last, "=")
end, { desc = "Align at =" })
