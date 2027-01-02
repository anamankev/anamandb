package hopdb.client;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.ParameterizedType;
import java.lang.reflect.RecordComponent;
import java.lang.reflect.Type;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Optional;

/** Turns rows and nodes into Java records by matching names. */
final class Records {
    private Records() {}

    static Object read(RecordComponent c, Record r) {
        try {
            c.getAccessor().setAccessible(true);
            return c.getAccessor().invoke(r);
        } catch (ReflectiveOperationException e) {
            throw new IllegalArgumentException("can't read " + c.getName() + " of " + r.getClass().getName(), e);
        }
    }

    static <T> T make(Class<T> type, Map<String, ?> from) {
        var parts = type.getRecordComponents();
        var types = new Class<?>[parts.length];
        var values = new Object[parts.length];
        for (int i = 0; i < parts.length; i++) {
            String name = parts[i].getName();
            types[i] = parts[i].getType();
            boolean optional = types[i] == Optional.class;
            // A missing property is null in a graph, so only fields that can't hold null are refused.
            if (!from.containsKey(name) && types[i].isPrimitive()) throw new IllegalArgumentException(type.getSimpleName() + "." + name + " has no matching column or property; there are " + from.keySet());
            values[i] = convert(from.get(name), optional ? ((ParameterizedType) parts[i].getGenericType()).getActualTypeArguments()[0] : parts[i].getGenericType(), type.getSimpleName() + "." + name);
            if (optional) values[i] = Optional.ofNullable(values[i]);
        }
        try {
            var c = type.getDeclaredConstructor(types);
            c.setAccessible(true);
            return c.newInstance(values);
        } catch (InvocationTargetException e) {
            throw e.getCause() instanceof RuntimeException r ? r : new IllegalArgumentException(e.getCause());
        } catch (ReflectiveOperationException e) {
            throw new IllegalArgumentException("can't create " + type.getName(), e);
        }
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    static Object convert(Object v, Type to, String where) {
        Class<?> c = to instanceof ParameterizedType p ? (Class<?>) p.getRawType() : to instanceof Class<?> k ? k : Object.class;
        if (v == null) {
            if (c.isPrimitive()) throw new IllegalArgumentException(where + " is null but its type is " + c);
            return null;
        }
        if (v instanceof Number n) {
            boolean whole = !(v instanceof Double);
            if (c == double.class || c == Double.class) return n.doubleValue();
            if (c == float.class || c == Float.class) return n.floatValue();
            if (whole && (c == long.class || c == Long.class) && v instanceof Long) return v;
            if (whole && (c == int.class || c == Integer.class)) return Math.toIntExact(n.longValue());
        }
        if (v instanceof Boolean && c == boolean.class) return v;
        if (v instanceof String s && c.isEnum()) return Enum.valueOf((Class) c, s);
        if (v instanceof List<?> l && c == List.class && to instanceof ParameterizedType p) {
            var out = new ArrayList<Object>(l.size());
            for (Object x : l) out.add(convert(x, p.getActualTypeArguments()[0], where));
            return out;
        }
        if (v instanceof Map<?, ?> m && c.isRecord()) return make((Class<?>) c, properties((Map<String, Object>) m));
        if (c.isInstance(v)) return v;
        throw new IllegalArgumentException(where + " is " + v + " (" + v.getClass().getSimpleName() + "), which doesn't fit " + c.getSimpleName());
    }

    /** A node or edge is read through its properties. */
    @SuppressWarnings("unchecked")
    static Map<String, Object> properties(Map<String, Object> m) {
        return (m.containsKey("_node") || m.containsKey("_edge")) && m.get("props") instanceof Map<?, ?> p ? (Map<String, Object>) p : m;
    }
}
