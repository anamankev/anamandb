package hopdb.client;

import java.io.IOException;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.time.Duration;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * A hopdb database over HTTP. One instance serves any number of threads.
 *
 * <pre>{@code
 * record Friend(String name, long shared) {}
 *
 * try (var db = Hopdb.connect("http://127.0.0.1:7979")) {
 *     var friends = db.query("""
 *         MATCH (a:Person {id: $id})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c)
 *         RETURN c.name AS name, count(b) AS shared
 *         ORDER BY shared DESC LIMIT 10""", Map.of("id", 7));
 *     friends.as(Friend.class).forEach(System.out::println);
 *     System.out.println(friends.trace());
 * }
 * }</pre>
 */
public final class Hopdb implements AutoCloseable {
    private final HttpClient http;
    private final URI base;
    private final String token;
    private final Duration timeout;
    private final int maxRows;
    private final boolean trace;

    private Hopdb(HttpClient http, URI base, String token, Duration timeout, int maxRows, boolean trace) {
        this.http = http;
        this.base = base;
        this.token = token;
        this.timeout = timeout;
        this.maxRows = maxRows;
        this.trace = trace;
    }

    /** Opens no connection yet: the first query does. */
    public static Hopdb connect(String url) {
        var http = HttpClient.newBuilder().version(HttpClient.Version.HTTP_1_1).connectTimeout(Duration.ofSeconds(5)).build();
        return new Hopdb(http, URI.create(url.replaceAll("/+$", "")), null, Duration.ofSeconds(30), 10_000, true);
    }

    /** A copy that logs in with this token. Copies share connections. */
    public Hopdb withToken(String token) {
        return new Hopdb(http, base, token, timeout, maxRows, trace);
    }

    /** A copy whose queries are stopped by the server after this long. The default is 30 seconds. */
    public Hopdb withTimeout(Duration timeout) {
        return new Hopdb(http, base, token, timeout, maxRows, trace);
    }

    /** A copy that returns at most this many rows. The default is 10,000. */
    public Hopdb withMaxRows(int maxRows) {
        return new Hopdb(http, base, token, timeout, maxRows, trace);
    }

    /** A copy whose results come without traces, for smaller answers. */
    public Hopdb withoutTrace() {
        return new Hopdb(http, base, token, timeout, maxRows, false);
    }

    public Result query(String query) {
        return query(query, Map.of());
    }

    /** Runs one statement. Parameters can be numbers, text, lists, maps, arrays and records. */
    public Result query(String query, Map<String, ?> params) {
        var b = options();
        b.put("query", query);
        b.put("params", params);
        return new Result(send("/v1/query", b));
    }

    /** Runs all statements or none of them. Later statements see what earlier ones wrote. */
    @SuppressWarnings("unchecked")
    public List<Result> transaction(List<Statement> statements) {
        var b = options();
        b.put("statements", statements);
        var out = new ArrayList<Result>();
        for (Object r : (List<Object>) send("/v1/transaction", b).get("results")) out.add(new Result((Map<String, Object>) r));
        return out;
    }

    public List<Result> transaction(Statement... statements) {
        return transaction(List.of(statements));
    }

    /** Counts, labels, relationship types and indexes. */
    public Map<String, Object> schema() {
        return send("/v1/schema", null);
    }

    /** Builds indexes for slow queries seen so far, keeping those that help. */
    @SuppressWarnings("unchecked")
    public List<Map<String, Object>> tune() {
        return (List<Map<String, Object>>) send("/v1/tune", options()).get("changes");
    }

    private Map<String, Object> options() {
        var m = new LinkedHashMap<String, Object>();
        m.put("timeout_ms", timeout.toMillis());
        m.put("max_rows", maxRows);
        m.put("trace", trace);
        return m;
    }

    @SuppressWarnings("unchecked")
    private Map<String, Object> send(String path, Map<String, Object> body) {
        // The server enforces the timeout; this one is for a server that stopped answering.
        var r = HttpRequest.newBuilder(URI.create(base + path)).timeout(timeout.plusSeconds(10));
        if (token != null) r.header("Authorization", "Bearer " + token);
        if (body != null) r.header("Content-Type", "application/json").POST(HttpRequest.BodyPublishers.ofString(Json.write(body)));
        HttpResponse<String> a;
        try {
            a = http.send(r.build(), HttpResponse.BodyHandlers.ofString());
        } catch (IOException e) {
            throw new HopdbException("connection", "no answer from " + base + ": " + e, e);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new HopdbException("connection", "interrupted while waiting for " + base, e);
        }
        Object j;
        try {
            j = Json.parse(a.body());
        } catch (IllegalArgumentException e) {
            throw new HopdbException("connection", base + " answered " + a.statusCode() + " without JSON: is this a hopdb server?", e);
        }
        if (j instanceof Map<?, ?> m && m.get("error") instanceof Map<?, ?> e && a.statusCode() >= 400) throw new HopdbException((String) e.get("code"), (String) e.get("message"), null);
        if (a.statusCode() != 200 || !(j instanceof Map<?, ?>)) throw new HopdbException("connection", base + " answered " + a.statusCode(), null);
        return (Map<String, Object>) j;
    }

    @Override
    public void close() {
        http.close();
    }
}
