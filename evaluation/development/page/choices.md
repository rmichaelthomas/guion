## Choices made while building

Each is Claude's choice, listed so it can be struck.

- Record and field names of `std:page`, and one block for a whole table, at its first cell, with its rows, its header and each cell's links.
- A thing declared inside another is an entry of its own in `declared`, naming its parent and the property it is under. A microdata scope that is another's property names it too.
- `facts` (dates, references, sections, values, terms) are kept from Koncord's reading, though the build did not name them.
- `cut_by` lists every limit that stopped something, and `cut` is whether there is one. What lies past the block limit is not called furniture.
- A field whose `type` and label say nothing has an empty `asks_for`; a password field's `value` is given as the page wrote it, like any other.
- `sends_elsewhere` is given for `under_the_other` as well as `different_host`, so that a caller decides; it is given again for a button that sends to a host of its own.
- `level` is a whole number: `aria-level="2.5"` reads as 2.
- `diff_blocks` treats a block as the same only when its text is the same to the character.
- Comparing two texts the other way round gives the same answer read backwards; the build asked only that the counts swap.
- `url_resolve` percent-encodes what an address cannot hold (a space, a letter outside ASCII) and leaves an existing `%` alone.
- Reading the page showed that machine code copied a record's list of numbers on every read. That is fixed in the runtime rather than worked round in the module.
