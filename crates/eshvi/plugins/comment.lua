-- gc and a motion comments lines out, or takes the comments away if all of them are comments:
-- gcc for this line, gcip for a paragraph, gc for what is selected.
--
-- It comes with Eshvi, which has it also without this file; a file of this name in the folder
-- plugins beside init.lua is used instead. plugin.disable("comment") in init.lua leaves it out.

operator("gc", function(ed, range)
  local sign = ed.comment()
  if not sign then
    error("there is no sign for comments in " .. (ed.filetype() or "this file"), 0)
  end
  local lines = ed.lines(range.first, range.last)

  -- Where the text starts in the line that is indented least.
  local indent
  local comments = true
  for _, line in ipairs(lines) do
    local blanks, rest = line:match("^(%s*)(.*)$")
    if rest ~= "" then
      if not indent or #blanks < #indent then indent = blanks end
      if rest:sub(1, #sign) ~= sign then comments = false end
    end
  end
  -- (There are only empty lines.)
  if not indent then return end

  for i, line in ipairs(lines) do
    if line:match("%S") then
      if comments then
        local blanks, rest = line:match("^(%s*)(.*)$")
        lines[i] = blanks .. rest:sub(#sign + 1):gsub("^ ", "")
      else
        lines[i] = line:sub(1, #indent) .. sign .. " " .. line:sub(#indent + 1)
      end
    end
  end
  ed.set_lines(range.first, range.last, lines)
end, { desc = "Comment, or no longer" })
