package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertEquals;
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

/**
 * Log provider (System.Logger -> JUL) dan toString tidak pernah memuat kode, nomor, token, kunci, atau MAC. Yang menulis
 * log hanya factory (konfigurasi) dan rs-wa-otp-form (kode tidak terkirim); keduanya dijalankan di sini.
 */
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

    /**
     * K4 review kode 96090bc: jalur log autentikator (render "kode tidak terkirim") benar-benar dijalankan, untuk setiap
     * alasan yang dapat terjadi saat kirim; log hanya memuat kelas alasan.
     */
    @Test
    void authenticatorNotSentLogHasOnlyReason() {
        Fixtures.FakeRelay relay = new Fixtures.FakeRelay();
        RsWaOtpFormAuthenticator auth = new RsWaOtpFormAuthenticator(
                new OtpEngine(Fixtures.parsed("production"), relay, new SecureRandom()), new Fakes.Events());
        for (java.util.function.Function<RelayClient.Request, RelayClient.Response> answer : List.<java.util.function.Function<
                RelayClient.Request, RelayClient.Response>>of(r -> new RelayClient.Failed("transport " + Fixtures.PHONE),
                r -> new RelayClient.Rejected(), r -> new RelayClient.RateLimited(), relay::issue)) {
            relay.answer = answer;
            KcHarness h = new KcHarness();
            h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
            auth.authenticate(h.ctx);
        }
        assertEquals(4, lines.size(), "satu baris log per kode tidak terkirim: " + lines);
        assertTrue(lines.get(3).contains("STATIC_IN_PRODUCTION"), lines.get(3));
        assertNoSecrets(lines);
    }

    /** Email pemberitahuan rs-wa-enroll gagal: log hanya kelas galat (pesan SMTP dapat memuat alamat dan isi). */
    @Test
    void enrollNotifierFailureLogsOnlyErrorClass() {
        Fakes.Rec mail = new Fakes.Rec().on("send", a -> {
            throw new IllegalStateException("SMTP menolak hr@uji.invalid " + Fixtures.PHONE);
        });
        org.keycloak.email.EmailTemplateProvider p = Fakes.fake(org.keycloak.email.EmailTemplateProvider.class, mail);
        org.keycloak.models.KeycloakSession s = Fakes.fake(org.keycloak.models.KeycloakSession.class,
                new Fakes.Rec().on("getProvider", a -> p));
        assertFalse(EnrollNotifier.KEYCLOAK.bound(s, null, null, "7890", false));
        assertEquals(java.util.List.of("send"), mail.calls.stream().filter("send"::equals).toList());
        assertEquals(java.util.Map.of(EnrollNotifier.ATTR_HINT, "7890", EnrollNotifier.ATTR_RECOVERY, false),
                mail.last("send")[3], "templat hanya menerima 4 digit terakhir");
        assertEquals(1, lines.size(), lines.toString());
        assertTrue(lines.get(0).contains("IllegalStateException"), lines.get(0));
        assertFalse(lines.get(0).contains("uji.invalid"), lines.get(0));
        assertNoSecrets(lines);
    }

    @Test
    void recordsAndResultsNeverExposeCodeOrPhone() {
        Fixtures.FakeRelay relay = new Fixtures.FakeRelay();
        OtpEngine e = new OtpEngine(Fixtures.parsed("local"), relay, new SecureRandom());
        Fixtures.MapNotes notes = new Fixtures.MapNotes();
        OtpEngine.SendResult r = e.send(Fixtures.subject(), notes, Fixtures.SESSION, Fixtures.TAB, Fixtures.T0);
        e.verify(Fixtures.subject(), notes, "AAAAAA", Fixtures.T0);
        assertTrue(lines.isEmpty(), "mesin OTP tidak menulis log: " + lines);
        List<String> texts = new ArrayList<>();
        texts.add(r.toString());
        texts.add(Fixtures.subject().toString());
        texts.add(relay.requests.get(0).toString());
        texts.add(String.valueOf(ChallengeRecord.decode(notes.get(OtpEngine.NOTE_CHALLENGE))));
        texts.add(Fixtures.parsed("local").toString());
        assertNoSecrets(texts);
    }

    private static void assertNoSecrets(List<String> texts) {
        for (String t : texts) {
            for (String secret : new String[] {Fixtures.CODE, Fixtures.PHONE, "81234567890", Fixtures.TOKEN, Fixtures.KEY_B64}) {
                assertFalse(t.contains(secret), "teks memuat rahasia: " + t);
            }
        }
    }
}
