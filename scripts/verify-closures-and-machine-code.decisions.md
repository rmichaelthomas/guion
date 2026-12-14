# Verification: closures and machine code (known issues 22, 48, 49 and 50)

Every check below is a command. Known issues 22 and 49 are closed; 48 and 50 name what still runs
on the interpreter and why.

## Decisions

| Decision | Why |
|---|---|
| The per-element native call makes the common call straight, and the call on a stack of its own out of line with its arguments by value | The deep-recursion change built a closure over the call's arguments, which made the common call keep them in memory: 9% on 50,000,000 batched calls. A1 compares against the commit before that change. |
| A call through a function value reaches only the functions made into values of its type | The value's type is read where the value was made, from a parameter's type or a call's result, through locals; where it cannot be told, every function value with that many parameters is a target. Recursion is found with strongly connected components, so a function on a cycle reached through another path is recursive too. |
| A push to a list local another name may hold is decided at run time only for lists of `Int` and `Bool`, outside loops, in functions whose loops do not allocate | The copy is a new list the arena keeps until the call returns: inside a loop one would be kept per turn where the interpreter frees each. A loop safepoint stores lists again under new handles, so a dead local's handle would no longer name the list it holds. Lists of `Float64`, `Text`, records and rows are copied differently by the interpreter (`Shared::make_mut` keeps boxed floats boxed). |
| A list or array read out of a record or list in such a function is marked as not owned | The container holds it, so the interpreter finds a second holder at the update; the analysis accepts it only when the container is held by a parameter or local for the whole call (stored once, outside every loop, never replaced in place). |
| The Windows stack is a committed `VirtualAlloc` mapping with a `PAGE_NOACCESS` guard page, and `StackBase`, `StackLimit` and `DeallocationStack` in the TEB are switched with it | Stack probes (`__chkstk`) and the system's overflow handling read those bounds. Built for Windows here (B4 or B5), not run: there is no Windows machine. |
| The workspace tests run in release | As the previous batch's verification did; the debug run is part of E5. |
