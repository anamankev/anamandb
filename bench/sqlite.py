"""The same graph and questions in SQLite, with the indexes a careful person would add."""
import os, sqlite3, sys, time
d = sys.argv[1]; p = d + "/bench.sqlite"
for x in ("", "-wal", "-shm"):
    if os.path.exists(p + x): os.remove(p + x)
c = sqlite3.connect(p, isolation_level=None)
c.executescript("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA cache_size=-524288; PRAGMA mmap_size=1073741824;"
  "CREATE TABLE p(id INTEGER PRIMARY KEY, name TEXT); CREATE TABLE f(src INT, dst INT, id INT, PRIMARY KEY(src,dst,id)) WITHOUT ROWID; CREATE TABLE g(src INT, dst INT, id INTEGER PRIMARY KEY); CREATE INDEX gs ON g(src,dst); CREATE INDEX gd ON g(dst,src);")
N = 50000
c.execute("BEGIN"); c.executemany("INSERT INTO p VALUES(?,?)", ((i, f"person {i}") for i in range(N)))
c.executemany("INSERT INTO f VALUES(?,?,?)", ((*map(int, l.split(",")), i) for i, l in enumerate(open(d + "/edges.csv"))))
c.execute("CREATE INDEX fd ON f(dst,src)"); c.execute("COMMIT"); c.execute("ANALYZE")
print("SQLite", sqlite3.sqlite_version)
def reach(d):
    """Everyone within d hops: one join per depth, merged by UNION. In our runs this beat WITH RECURSIVE by 3 to 5 times."""
    walk = lambda h: f"SELECT f{h}.dst FROM f f1 " + " ".join(f"JOIN f f{i} ON f{i}.src=f{i-1}.dst" for i in range(2, h + 1)) + " WHERE f1.src=?1"
    return "SELECT count(*) FROM (" + " UNION ".join(walk(h) for h in range(1, d + 1)) + ")"
for name, q, k in [("point read by id", "SELECT name FROM p WHERE id=?", 1000), ("1 hop, neighbour names", "SELECT name FROM f JOIN p ON p.id=dst WHERE src=?", 1000),
  ("2 hops, count paths", "SELECT count(*) FROM f a JOIN f b ON b.src=a.dst WHERE a.src=? AND b.id<>a.id", 1000), ("3 hops, distinct people reached", reach(3), 300), ("4 hops, distinct people reached", reach(4), 60)]:
    v = []; s = 0
    for i in range(k):
        t = time.perf_counter(); r = c.execute(q, (i * 47 % N,)).fetchall(); v.append((time.perf_counter() - t) * 1e6)
        if r and isinstance(r[0][0], int): s += r[0][0]
    v.sort(); print(f"{name:<44} p50 {v[len(v)//2]:>9.1f} us   p99 {v[len(v)*99//100]:>9.1f} us" + (f"\n{'':<44} checksum {s}" if s else ""))
t = time.perf_counter()
for i in range(500): c.execute("INSERT INTO g(src,dst) VALUES(?,?)", (i * 7919 % N, i * 104729 % N))
print(f"durable edge writes,  1 client {'':<18} {500 / (time.perf_counter() - t):>9.0f} commits/s")
