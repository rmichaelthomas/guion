# Noise band: three repeat rounds on one binary

`noise-sonnet-a`, `-b` and `-c` repeat round four with nothing changed: the same guion 0.18.0 binary, the same core reference, the same model (Sonnet), the same twelve tasks. They show how far the figures move by chance.

| round | Guion pass | Guion turns | Guion tokens | Python pass | Python turns | Python tokens |
|---|---|---:|---:|---|---:|---:|
| round four | 12/12 | 80 | 1.50M | 12/12 | 52 | 0.48M |
| a | 12/12 | 88 | 1.60M | 12/12 | 56 | 0.54M |
| b | 12/12 | 83 | 1.55M | 12/12 | 58 | 0.53M |
| c | 12/12 | 83 | 1.58M | 12/12 | 57 | 0.49M |

Across the four, Guion's turns span 8 and its tokens 0.10M; Python's span 6 and 0.06M. A difference between two rounds smaller than that says nothing. Wall time is not comparable: rounds b and c ran while other work used the machine.
