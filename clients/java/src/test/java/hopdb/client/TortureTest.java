package hopdb.client;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import org.junit.jupiter.api.Test;

class TortureTest {
    @Test
    void moneyIsNeverLostOrMade() throws Exception {
        var t = Torture.run(4, 32, 800);
        assertEquals(List.of(), t.problems);
        assertTrue(t.confirmed.size() > 100 && t.reads.get() > 10, "too little happened to prove anything");
    }
}
