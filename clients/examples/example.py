import hopdb

with hopdb.connect("http://127.0.0.1:7979") as db:
    r = db.query("""
        MATCH (a:Person {id: $id})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c)
        WHERE NOT (a)-[:FOLLOWS]->(c) AND c <> a
        RETURN c.name AS name, count(b) AS shared
        ORDER BY shared DESC, name LIMIT 3""", id=7)

    for row in r:
        print(row["name"], row["shared"])
    print(r.trace)
