package hopdb.client;

import java.util.List;
import java.util.Map;

/** What the database did to answer a query. Times are in microseconds. */
public record Trace(long id, double totalMicros, double planMicros, double runMicros, double commitMicros, long edgesWalked, List<Step> steps, Map<String, Object> raw) {
    /** One step of the plan. {@code reads} counts lookups, seeks and rows read from storage. */
    public record Step(String name, String detail, int depth, long rowsIn, long rowsOut, double micros, long reads) {}

    private static double num(Map<?, ?> m, String k) {
        return m.get(k) instanceof Number n ? n.doubleValue() : 0;
    }

    static Trace of(Map<String, Object> m) {
        var steps = ((List<?>) m.getOrDefault("ops", List.of())).stream().map(x -> {
            var o = (Map<?, ?>) x;
            var r = (Map<?, ?>) o.get("reads");
            return new Step((String) o.get("op"), (String) o.get("detail"), (int) num(o, "depth"), (long) num(o, "rows_in"), (long) num(o, "rows_out"), num(o, "us"), (long) (num(r, "gets") + num(r, "seeks") + num(r, "rows")));
        }).toList();
        return new Trace((long) num(m, "id"), num(m, "total_us"), num(m, "plan_us"), num(m, "exec_us"), num(m, "commit_us"), (long) num(m, "edges_walked"), steps, m);
    }

    @Override
    public String toString() {
        var b = new StringBuilder(String.format("%.1f us, %d links walked%n", totalMicros, edgesWalked));
        for (Step s : steps) b.append(String.format("%10.1f us %8d rows %8d reads  %s%s %s%n", s.micros, s.rowsOut, s.reads, "  ".repeat(s.depth), s.name, s.detail));
        return b.toString();
    }
}
