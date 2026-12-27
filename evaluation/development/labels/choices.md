## Choices made while building

Each was left open by the design and can be struck.

- **Redirects.** The HTTP client already refuses a redirect to another origin before it sends anything, so there is no second gate after a redirect. A test starts a second server and finds that it receives no byte (T10).
- **An error a program turns into a value** (`TaskError`) has its text withheld whenever it is labelled, whatever the rules say about standard error, because the program may send that value anywhere.
- **A target worked out from labelled data is not named** in a refusal, a question for a grant, or a run's list of effects, where it reads `(withheld)`.
- **The text of a runtime error whose contents the flow analysis does not know** is withheld when anything the instruction took was labelled. It is not counted as a refusal, because `terms check` does not report it.
- **Paths** compare without the parts that change nothing (`./report.csv` is `report.csv`), in `terms check` too, so that both decide alike. No existing fixture or example gives another answer.
- **`guion terms rules FILE`** prints the rules as the runtime takes them, so an application that embeds Guion needs no reader of terms.
- **`--record`** is refused only for a program that labels data; `--replay` is allowed, and the replayed run is held to the terms.
- **A run can be stricter than the static check in two cases**, where only the run can know: a path that leads through a symbolic link to a file a rule names, and labels an application gives its arguments.
- **The browser VM does not enforce terms.** Nothing in a browser runs a program under them.
