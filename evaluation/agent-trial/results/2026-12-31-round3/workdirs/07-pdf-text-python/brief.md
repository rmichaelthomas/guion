# PDF text

Invocation: `PROGRAM doc.pdf`

Print `pages: N`, then for each page in order `page I: TEXT`, where TEXT is the page's text with every run of white space (line breaks included) turned into one space and none at either end (a blank page gives `page I: ` with a trailing space). Then print `words: W`, the number of space-separated pieces over all pages.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
