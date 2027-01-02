package hopdb.client;

import static org.junit.jupiter.api.Assertions.*;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import org.junit.jupiter.api.Test;

class ClientTest {
    enum Role { ADMIN, USER }
    record Pet(String name) {}
    record Person(long id, String name, int age, Role role, List<Double> scores, Optional<String> email, Pet pet) {}

    @Test
    @SuppressWarnings("unchecked")
    void conformance() throws Exception {
        try (var s = new ServerForTests(Map.of()); var db = Hopdb.connect(s.url)) {
            for (var o : (List<Map<String, Object>>) Json.parse(Files.readString(Path.of("../conformance.json")))) {
                String name = (String) o.get("name");
                var c = o.containsKey("max_rows") ? db.withMaxRows(((Long) o.get("max_rows")).intValue()) : db;
                org.junit.jupiter.api.function.Executable run = () -> {
                    if (o.get("transaction") instanceof List<?> l) {
                        var r = c.transaction(l.stream().map(x -> (Map<String, Object>) x).map(x -> new Statement((String) x.get("query"), (Map<String, Object>) x.getOrDefault("params", Map.of()))).toList());
                        assertEquals(o.get("results"), r.stream().map(x -> x.rows().stream().map(Row::values).toList()).toList(), name);
                        return;
                    }
                    var r = c.query((String) o.get("query"), (Map<String, Object>) o.getOrDefault("params", Map.of()));
                    assertEquals(o.get("rows"), r.rows().stream().map(Row::values).toList(), name);
                    if (o.containsKey("columns")) assertEquals(o.get("columns"), r.columns(), name);
                    assertEquals(o.getOrDefault("truncated", false), r.truncated(), name);
                    ((Map<String, Long>) o.getOrDefault("counts", Map.of())).forEach((k, v) -> assertEquals(v, r.count(k), name));
                    if (o.containsKey("edges_walked")) {
                        assertEquals(o.get("edges_walked"), r.trace().edgesWalked(), name);
                        assertFalse(r.trace().steps().isEmpty(), name);
                    }
                };
                if (o.containsKey("error")) assertEquals(o.get("error"), assertThrows(HopdbException.class, run, name).code(), name);
                else assertDoesNotThrow(run, name);
            }
        }
    }

    @Test
    void recordsGoInAndOut() throws Exception {
        try (var s = new ServerForTests(Map.of()); var db = Hopdb.connect(s.url)) {
            var ada = Map.of("id", 1, "name", "Ada", "age", 36, "role", Role.ADMIN, "scores", new double[] {1, 2.5});
            db.query("CREATE (p:Person) SET p = $p", Map.of("p", ada));
            var want = new Person(1, "Ada", 36, Role.ADMIN, List.of(1.0, 2.5), Optional.empty(), null);
            assertEquals(List.of(want), db.query("MATCH (p:Person) RETURN p").as(Person.class));
            assertEquals(List.of(want), db.query("MATCH (p:Person) RETURN p.id AS id, p.name AS name, p.age AS age, p.role AS role, p.scores AS scores").as(Person.class));
            assertEquals(new Pet("Rex"), db.query("RETURN $p AS p", Map.of("p", new Pet("Rex"))).single().get("p", Pet.class));
            var row = db.query("MATCH (p:Person) RETURN p.name AS name, p.age AS age, p.missing AS gone").single();
            assertEquals("Ada", row.getString("name"));
            assertEquals(36, row.getLong("age"));
            assertNull(row.get("gone"));
            assertThrows(IllegalArgumentException.class, () -> row.getLong("name"));
            assertThrows(IllegalArgumentException.class, () -> row.getLong("gone"));
            assertThrows(IllegalArgumentException.class, () -> row.get("typo"));
            record NoSuch(long nope) {}
            assertThrows(IllegalArgumentException.class, () -> db.query("RETURN 1 AS x").as(NoSuch.class));
            assertThrows(IllegalArgumentException.class, () -> db.query("RETURN $x", Map.of("x", Double.NaN)));
            assertNull(db.withoutTrace().query("RETURN 1").trace());
        }
    }

    @Test
    void tokensAndFailures() throws Exception {
        try (var s = new ServerForTests(Map.of("HOPDB_TOKEN", "w", "HOPDB_READ_TOKEN", "r")); var db = Hopdb.connect(s.url + "/")) {
            assertEquals("unauthorized", assertThrows(HopdbException.class, () -> db.query("RETURN 1")).code());
            assertEquals("read_only", assertThrows(HopdbException.class, () -> db.withToken("r").query("CREATE (:X)")).code());
            assertEquals(1, db.withToken("w").query("CREATE (:X)").count("nodes_created"));
            assertEquals(1L, db.withToken("r").schema().get("nodes"));
            s.kill();
            assertEquals("connection", assertThrows(HopdbException.class, () -> db.query("RETURN 1")).code());
        }
    }

    @Test
    void oneClientManyThreads() throws Exception {
        try (var s = new ServerForTests(Map.of()); var db = Hopdb.connect(s.url); var pool = Executors.newVirtualThreadPerTaskExecutor()) {
            db.query("CREATE (:Counter {n: 0})");
            var all = new java.util.ArrayList<Future<?>>();
            for (int i = 0; i < 500; i++) all.add(pool.submit(() -> db.query("MATCH (c:Counter) SET c.n = c.n + 1")));
            for (var f : all) f.get();
            assertEquals(500, db.query("MATCH (c:Counter) RETURN c.n AS n").single().getLong("n"));
        }
    }

    @Test
    void jsonRefusesBrokenText() {
        for (String bad : List.of("", "{", "[1,]", "{\"a\" 1}", "\"abc", "\"\\q\"", "nul", "1 2", "--1", "\"\\u12\"")) assertThrows(IllegalArgumentException.class, () -> Json.parse(bad), bad);
        assertThrows(IllegalArgumentException.class, () -> Json.parse("[".repeat(100_000)));
    }
}
