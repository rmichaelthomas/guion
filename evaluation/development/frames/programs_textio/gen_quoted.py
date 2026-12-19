"""Writes data/rows_quoted.csv: 1,000,000 rows with a text column that has quotes, commas and line ends in it.
    python3 gen_quoted.py
"""
import os, random
random.seed(5)
words = ["alpha", "beta, gamma", "delta \"quoted\" word", "epsilon", "zeta\nline two", "eta", "theta, iota"]
here = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(here, "data", "rows_quoted.csv"), "w") as f:
    f.write("id,group,x,name,flag\n")
    for i in range(1000000):
        w = random.choice(words)
        name = '"' + w.replace('"', '""') + '"' if (',' in w or '"' in w or '\n' in w or i % 3 == 0) else w
        f.write(f"{i},g{random.randrange(1000):03d},{random.random():.6f},{name},{'true' if random.random() < .5 else 'false'}\n")
