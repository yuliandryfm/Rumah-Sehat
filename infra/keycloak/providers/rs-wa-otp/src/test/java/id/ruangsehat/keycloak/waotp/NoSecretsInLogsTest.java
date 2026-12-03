package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.logging.Handler;
import java.util.logging.Level;
import java.util.logging.LogRecord;
import java.util.logging.Logger;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;

/** Log provider (System.Logger -> JUL) tidak pernah memuat kode, nomor, token, kunci, atau MAC. */
class NoSecretsInLogsTest {
    private final List<String> lines = new ArrayList<>();
    private final Logger root = Logger.getLogger("id.ruangsehat.keycloak.waotp");
    private final Handler h = new Handler() {
        @Override
        public void publish(LogRecord r) {
            String msg = r.getMessage();
            Object[] p = r.getParameters();
            lines.add(p == null ? msg : java.text.MessageFormat.format(msg, p));
        }

        @Override
        public void flush() {}

        @Override
        public void close() {}
    };

    @BeforeEach
    void attach() {
        root.setLevel(Level.ALL);
        root.addHandler(h);
    }

    @AfterEach
    void detach() {
        root.removeHandler(h);
    }

    @Test
    void factoryLogsOnlyOptionNamesAndKeyIds() {
        Map<String, String> o = new HashMap<>(Fixtures.options(""));
        o.put("relay-ca-file", "/tidak/ada.pem");
        RsWaOtpFormAuthenticatorFactory.engine(o::get, new SecureRandom());
        o.put("relay-token", "pendek");
        RsWaOtpFormAuthenticatorFactory.engine(o::get, new SecureRandom());
        o.put("relay-token", Fixtures.TOKEN);
        o.put("mac-key", "AAAA");
        RsWaOtpFormAuthenticatorFactory.engine(o::get, new SecureRandom());
        assertTrue(lines.size() >= 3, "galat konfigurasi tercatat: " + lines);
        assertTrue(lines.stream().anyMatch(l -> l.contains("relay-ca-file")));
        for (String l : lines) {
            for (String secret : new String[] {Fixtures.TOKEN, "pendek", Fixtures.KEY_B64, "AAAA", "/tidak/ada.pem"}) {
                assertFalse(l.contains(secret), "log memuat nilai opsi: " + l);
            }
        }
    }

    @Test
    void engineAndRecordsNeverExposeCodeOrPhone() {
        Fixtures.FakeRelay relay = new Fixtures.FakeRelay();
        OtpEngine e = new OtpEngine(Fixtures.parsed("local"), relay, new SecureRandom());
        Fixtures.MapNotes notes = new Fixtures.MapNotes();
        OtpEngine.SendResult r = e.send(Fixtures.subject(), notes, Fixtures.SESSION, Fixtures.TAB, Fixtures.T0);
        e.verify(Fixtures.subject(), notes, "AAAAAA", Fixtures.T0);
        List<String> texts = new ArrayList<>(lines);
        texts.add(r.toString());
        texts.add(Fixtures.subject().toString());
        texts.add(relay.requests.get(0).toString());
        texts.add(String.valueOf(ChallengeRecord.decode(notes.get(OtpEngine.NOTE_CHALLENGE))));
        texts.add(Fixtures.parsed("local").toString());
        for (String t : texts) {
            for (String secret : new String[] {Fixtures.CODE, Fixtures.PHONE, "81234567890", Fixtures.TOKEN, Fixtures.KEY_B64}) {
                assertFalse(t.contains(secret), "teks memuat rahasia: " + t);
            }
        }
    }
}
