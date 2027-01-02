package hopdb.client;

import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** One row. Values are null, Boolean, Long, Double, String, List or Map. */
public final class Row {
    private final List<String> columns;
    private final List<Object> values;

    Row(List<String> columns, List<Object> values) {
        this.columns = columns;
        this.values = values;
    }

    public List<Object> values() {
        return Collections.unmodifiableList(values);
    }

    public Object get(int column) {
        return values.get(column);
    }

    public Object get(String column) {
        int i = columns.indexOf(column);
        if (i < 0) throw new IllegalArgumentException("no column " + column + "; there are " + columns);
        return values.get(i);
    }

    /** The value converted to {@code type}, which can be a record when the value is a node or a map. */
    @SuppressWarnings("unchecked")
    public <T> T get(String column, Class<T> type) {
        return (T) Records.convert(get(column), type, column);
    }

    public String getString(String column) {
        return get(column, String.class);
    }

    public long getLong(String column) {
        return (long) Records.convert(get(column), long.class, column);
    }

    public double getDouble(String column) {
        return (double) Records.convert(get(column), double.class, column);
    }

    public Map<String, Object> toMap() {
        var m = new LinkedHashMap<String, Object>();
        for (int i = 0; i < values.size(); i++) m.put(columns.get(i), values.get(i));
        return m;
    }

    @Override
    public String toString() {
        return toMap().toString();
    }
}
