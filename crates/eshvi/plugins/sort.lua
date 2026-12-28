-- :SortLines sorts the file's lines, or those it is given (:'<,'>SortLines for the selected
-- ones). :SortLines! sorts them backwards. Capitals and small letters are the same to it.
--
-- It comes with Eshvi, which has it also without this file; a file of this name in the folder
-- plugins beside init.lua is used instead. plugin.disable("sort") in init.lua leaves it out.

command("SortLines", { range = "whole file", desc = "Sort lines; capitals and small letters are the same" }, function(ed, args)
  local lines = ed.lines(args.first, args.last)
  -- (Each with its place, as table.sort can swap lines that are the same to it.)
  local sorted = {}
  for i, line in ipairs(lines) do
    sorted[i] = { key = line:lower(), at = i, line = line }
  end
  table.sort(sorted, function(a, b)
    if a.key ~= b.key then
      if args.bang then return a.key > b.key end
      return a.key < b.key
    end
    return a.at < b.at
  end)
  for i, one in ipairs(sorted) do
    lines[i] = one.line
  end
  ed.set_lines(args.first, args.last, lines)
end)
