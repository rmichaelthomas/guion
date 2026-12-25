import os
import sys
import time
import statistics

import pandas as pd
import pyarrow as pa

os.chdir(os.path.dirname(os.path.abspath(__file__)))


def write_stream(frame):
    table = pa.Table.from_pandas(frame)
    sink = pa.BufferOutputStream()
    with pa.ipc.new_stream(sink, table.schema) as writer:
        writer.write_table(table)
    return sink.getvalue()
frame = pd.read_csv('data/hi.csv'); name = frame['name']; other = frame.head(100000)[['name','id']]
x = frame['x']
ops = {
 "read_csv": lambda: pd.read_csv('data/hi.csv'),
 "read_feather_lz4": lambda: pd.read_feather('data/hi.lz4.feather'),
 "read_feather_none": lambda: pd.read_feather('data/hi.none.feather'),
 "read_ipc_stream": lambda: pa.ipc.open_stream(open('data/hi.arrows','rb').read()).read_all().to_pandas(),
 "write_csv": lambda: frame.to_csv('data/pd.csv'),
 "write_feather_lz4": lambda: frame.to_feather('data/pd.feather', compression='lz4'),
 "write_ipc_stream": lambda: write_stream(frame),
 "replace": lambda: name.str.replace('-', '/', regex=False),
 "len": lambda: name.str.len(),
 "slice": lambda: name.str.slice(5, 14),
 "upper": lambda: name.str.upper(),
 "contains": lambda: name.str.contains('123', regex=False),
 "startswith": lambda: name.str.startswith('user-1'),
 "split": lambda: name.str.split('-'),
 "equals": lambda: name == 'user-000000000-0',
 "sort": lambda: frame.sort_values('name', kind='stable'),
 "group_by_text": lambda: frame.groupby('name', sort=False)['x'].sum(),
 "join_on_text": lambda: frame.merge(other, on='name', how='inner'),
 "filter_rows": lambda: name[x > 0.5],
}
for k, f in ops.items():
    t = []
    for i in range(6):
        a = time.perf_counter(); f(); t.append((time.perf_counter()-a)*1000)
    print(k, round(statistics.median(t[1:]), 1))
