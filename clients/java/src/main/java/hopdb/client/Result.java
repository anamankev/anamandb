package hopdb.client;

import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.stream.Stream;

/** The rows of a query, what it changed, and its trace. */
public final class Result implements Iterable<Row> {
    private final List<String> columns;
    private final List<Row> rows;
    private final Map<String, Object> body;

    @SuppressWarnings("unchecked")
    Result(Map<String, Object> body) {
        this.body = body;
        this.columns = List.copyOf((List<String>) body.get("columns"));
        this.rows = ((List<List<Object>>) body.get("rows")).stream().map(v -> new Row(columns, v)).toList();
    }

    public List<String> columns() {
        return columns;
    }

    public List<Row> rows() {
        return rows;
    }

    /** True when the row limit cut the answer short. */
    public boolean truncated() {
        return Boolean.TRUE.equals(body.get("truncated"));
    }

    /** {@code nodes_created}, {@code nodes_deleted}, {@code edges_created}, {@code edges_deleted} or {@code props_set}. */
    public long count(String what) {
        return ((Map<?, ?>) body.get("counts")).get(what) instanceof Number n ? n.longValue() : 0;
    }

    /** Null if tracing was turned off for the request. */
    @SuppressWarnings("unchecked")
    public Trace trace() {
        return body.get("trace") instanceof Map<?, ?> t ? Trace.of((Map<String, Object>) t) : null;
    }

    /** The only row. */
    public Row single() {
        if (rows.size() != 1) throw new IllegalStateException("expected one row, got " + rows.size());
        return rows.getFirst();
    }

    /**
     * Rows as records. Fields are matched to columns by name; if the only column is a node or a map,
     * they are matched to its properties.
     */
    @SuppressWarnings("unchecked")
    public <T extends Record> List<T> as(Class<T> type) {
        return rows.stream().map(r -> {
            Map<String, Object> m = columns.size() == 1 && r.get(0) instanceof Map<?, ?> v ? Records.properties((Map<String, Object>) v) : r.toMap();
            return Records.make(type, m);
        }).toList();
    }

    public Stream<Row> stream() {
        return rows.stream();
    }

    @Override
    public Iterator<Row> iterator() {
        return rows.iterator();
    }
}
