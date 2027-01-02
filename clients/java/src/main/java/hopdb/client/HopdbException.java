package hopdb.client;

/** The database refused a request, or could not be reached. */
public final class HopdbException extends RuntimeException {
    private final String code;

    HopdbException(String code, String message, Throwable cause) {
        super(message, cause);
        this.code = code;
    }

    /**
     * {@code query}, {@code conflict}, {@code timeout}, {@code too_large}, {@code read_only},
     * {@code storage}, {@code unauthorized} or {@code connection}. After {@code connection} a write may
     * or may not have happened.
     */
    public String code() {
        return code;
    }
}
