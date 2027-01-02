package hopdb.client;

import java.util.Map;

/** One query and its parameters. */
public record Statement(String query, Map<String, ?> params) {
    public Statement(String query) {
        this(query, Map.of());
    }
}
