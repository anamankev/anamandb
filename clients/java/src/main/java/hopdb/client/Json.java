package hopdb.client;

import java.lang.reflect.RecordComponent;
import java.math.BigDecimal;
import java.math.BigInteger;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** Just enough JSON to talk to the server, so the client needs no dependencies. */
final class Json {
    private static final int MAX_DEPTH = 512;
    private final String s;
    private int i;
    private int depth;

    private Json(String s) {
        this.s = s;
    }

    /** Whole numbers become {@link Long}, others {@link Double}, objects a map that keeps its order. */
    static Object parse(String text) {
        var p = new Json(text);
        Object v = p.value();
        p.space();
        if (p.i != text.length()) throw p.bad("unexpected text after the end");
        return v;
    }

    private IllegalArgumentException bad(String why) {
        return new IllegalArgumentException("bad JSON at " + i + ": " + why);
    }

    private void space() {
        while (i < s.length() && " \t\r\n".indexOf(s.charAt(i)) >= 0) i++;
    }

    private char next() {
        if (i >= s.length()) throw bad("it ends too early");
        return s.charAt(i++);
    }

    private boolean eat(char c) {
        space();
        if (i < s.length() && s.charAt(i) == c) {
            i++;
            return true;
        }
        return false;
    }

    private void need(char c) {
        if (!eat(c)) throw bad("expected " + c);
    }

    private Object word(String w, Object v) {
        if (!s.startsWith(w, i)) throw bad("expected " + w);
        i += w.length();
        return v;
    }

    private Object value() {
        space();
        if (i >= s.length()) throw bad("it ends too early");
        return switch (s.charAt(i)) {
            case '{' -> nested(this::object);
            case '[' -> nested(this::array);
            case '"' -> string();
            case 't' -> word("true", true);
            case 'f' -> word("false", false);
            case 'n' -> word("null", null);
            default -> number();
        };
    }

    private Object nested(java.util.function.Supplier<Object> f) {
        if (++depth > MAX_DEPTH) throw bad("nested too deeply");
        i++;
        Object v = f.get();
        depth--;
        return v;
    }

    private Object object() {
        var m = new LinkedHashMap<String, Object>();
        if (eat('}')) return m;
        do {
            space();
            String k = string();
            need(':');
            m.put(k, value());
        } while (eat(','));
        need('}');
        return m;
    }

    private Object array() {
        var l = new ArrayList<Object>();
        if (eat(']')) return l;
        do l.add(value()); while (eat(','));
        need(']');
        return l;
    }

    private String string() {
        if (next() != '"') throw bad("expected a string");
        int from = i;
        while (i < s.length() && s.charAt(i) != '"' && s.charAt(i) != '\\') i++;
        var b = new StringBuilder(s.substring(from, i));
        for (;;) {
            char c = next();
            if (c == '"') return b.toString();
            if (c != '\\') {
                b.append(c);
                continue;
            }
            char e = next();
            switch (e) {
                case '"', '\\', '/' -> b.append(e);
                case 'b' -> b.append('\b');
                case 'f' -> b.append('\f');
                case 'n' -> b.append('\n');
                case 'r' -> b.append('\r');
                case 't' -> b.append('\t');
                case 'u' -> {
                    if (i + 4 > s.length()) throw bad("it ends too early");
                    b.append((char) Integer.parseInt(s, i, i + 4, 16));
                    i += 4;
                }
                default -> throw bad("unknown escape \\" + e);
            }
        }
    }

    private Object number() {
        int from = i;
        boolean whole = true;
        for (; i < s.length() && "+-.eE0123456789".indexOf(s.charAt(i)) >= 0; i++) whole &= ".eE".indexOf(s.charAt(i)) < 0;
        String t = s.substring(from, i);
        try {
            if (!whole) return Double.valueOf(t);
            return t.length() < 19 ? (Object) Long.parseLong(t) : fit(new BigInteger(t));
        } catch (NumberFormatException e) {
            throw bad("expected a value");
        }
    }

    private static Object fit(BigInteger n) {
        return n.bitLength() < 64 ? (Object) n.longValue() : n;
    }

    static String write(Object v) {
        var b = new StringBuilder();
        write(b, v, 0);
        return b.toString();
    }

    private static void write(StringBuilder b, Object v, int depth) {
        if (depth > MAX_DEPTH) throw new IllegalArgumentException("a parameter is nested too deeply, or contains itself");
        switch (v) {
            case null -> b.append("null");
            case Boolean x -> b.append(x);
            case Double x when !Double.isFinite(x) -> throw new IllegalArgumentException("numbers must be finite");
            case Float x when !Float.isFinite(x) -> throw new IllegalArgumentException("numbers must be finite");
            case BigDecimal x -> b.append(x);
            case Number x -> b.append(x);
            case CharSequence x -> quote(b, x);
            case Character x -> quote(b, x.toString());
            case Enum<?> x -> quote(b, x.name());
            case Map<?, ?> m -> {
                char sep = '{';
                for (var e : m.entrySet()) {
                    b.append(sep);
                    quote(b, String.valueOf(e.getKey()));
                    b.append(':');
                    write(b, e.getValue(), depth + 1);
                    sep = ',';
                }
                b.append(sep == '{' ? "{}" : "}");
            }
            case Iterable<?> l -> {
                char sep = '[';
                for (Object x : l) {
                    b.append(sep);
                    write(b, x, depth + 1);
                    sep = ',';
                }
                b.append(sep == '[' ? "[]" : "]");
            }
            case Record r -> {
                var m = new LinkedHashMap<String, Object>();
                for (RecordComponent c : r.getClass().getRecordComponents()) m.put(c.getName(), Records.read(c, r));
                write(b, m, depth + 1);
            }
            default -> {
                if (!v.getClass().isArray()) throw new IllegalArgumentException("can't send a " + v.getClass().getName() + " as a parameter");
                var l = new ArrayList<Object>();
                for (int i = 0, n = java.lang.reflect.Array.getLength(v); i < n; i++) l.add(java.lang.reflect.Array.get(v, i));
                write(b, (List<?>) l, depth + 1);
            }
        }
    }

    private static void quote(StringBuilder b, CharSequence s) {
        b.append('"');
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '"' || c == '\\') b.append('\\').append(c);
            else if (c < ' ') b.append(String.format("\\u%04x", (int) c));
            else b.append(c);
        }
        b.append('"');
    }
}
