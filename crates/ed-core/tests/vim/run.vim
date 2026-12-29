" Vim's answers for the cases in cases.txt (see tests/vim.rs), to vim.out:
"   script -q /dev/null vim -Nu NONE -i NONE -n -S run.vim
" (In a terminal of its own: without one, `:s///c` reads its answers a line at a time.)
set encoding=utf-8 termencoding=utf-8
" What Neovim and Eshvi have, and plain Vim hasn't.
set nostartofline
set autoindent backspace=indent,eol,start nrformats=bin,hex nojoinspaces
" (After an error, showing the mode would wait for a key.)
set noshowmode
nnoremap Y y$
let g:cases = readfile('cases.txt')
function Case(line)
  let l:i = stridx(a:line, '|')
  let l:text = substitute(strpart(a:line, 0, l:i), '\\t', "\t", 'g')
  let l:keys = substitute(strpart(a:line, l:i + 1), '<\([^<>|]*\)>', '\=eval("\"\\<" . submatch(1) . ">\"")', 'g')
  silent! %bwipeout!
  enew!
  set tabstop=8 shiftwidth=8 noexpandtab noignorecase nosmartcase
  delmarks A-Z
  call setcharsearch({'char': ''})
  let @/ = ''
  for l:r in split('abcdefgz0123456789-"', '\zs')
    call setreg(l:r, '')
  endfor
  setlocal undolevels=-1
  call setline(1, split(l:text, '\\n', 1))
  setlocal undolevels=1000
  call cursor(1, 1)
  normal! m'
  clearjumps
  " So that nothing is left of the case before: `.` and the registers.
  call feedkeys("i\<Esc>\"ayy\"byyyy", 'xt')
  call feedkeys(l:keys, 'xt')
  let l:register = getregtype('"')[0] . ':' . substitute(substitute(getreg('"'), "\n", '\\n', 'g'), "\t", '\\t', 'g')
  call writefile([substitute(join(getline(1, '$'), '\n'), "\t", '\\t', 'g') . '|' . line('.') . ',' . col('.') . '|' . l:register], 'vim.out', 'a')
endfunction
" (A line for each: an error, such as a search that finds nothing, would end a `:for`.)
call writefile(map(range(len(g:cases)), '"call Case(g:cases[" . v:val . "])"'), 'calls.vim')
source calls.vim
qa!
