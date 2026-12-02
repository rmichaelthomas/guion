from datetime import datetime, timedelta

epoch = datetime(1970, 1, 1)
total = 0
for i in range(1000000):
    d = epoch + timedelta(microseconds=i * 86399999 + 1700000000000000)
    total = (total + d.year + d.month + d.day + d.hour + d.minute + d.second + d.microsecond) % 1000003
print(total)
