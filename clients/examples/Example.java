import hopdb.client.Hopdb;
import java.util.Map;

public class Example {
    record Suggestion(String name, int shared) {}

    public static void main(String[] args) {
        try (var db = Hopdb.connect("http://127.0.0.1:7979")) {
            var r = db.query("""
                MATCH (a:Person {id: $id})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c)
                WHERE NOT (a)-[:FOLLOWS]->(c) AND c <> a
                RETURN c.name AS name, count(b) AS shared
                ORDER BY shared DESC, name LIMIT 3""", Map.of("id", 7));

            r.as(Suggestion.class).forEach(System.out::println);
            System.out.println(r.trace());
        }
    }
}
