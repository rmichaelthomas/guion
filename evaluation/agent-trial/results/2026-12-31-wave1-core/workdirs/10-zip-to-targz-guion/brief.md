# Repack an archive

Invocation: `PROGRAM input.zip output.tar.gz`

For every file in `input.zip` whose name ends in `.txt`, put into the gzip-compressed tar `output.tar.gz` a file with the same path but ending `.upper.txt` in place of `.txt`, holding the UTF-8 text converted to upper case (full Unicode case mapping). Leave all other files out.

Also put `MANIFEST.txt` at the root of the archive: one line `PATH SIZE_IN_BYTES` for each converted file (its new path and new size), sorted by path. The archive holds no other files. Print `files=N`, the number of converted files.

In a sample case, `expected/artifact.json` maps each file in the archive to its content.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
