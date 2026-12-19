package id.ruangsehat.keycloak.waotp;

import static id.ruangsehat.keycloak.waotp.Fixtures.T0;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import id.ruangsehat.keycloak.waotp.Fixtures.MapNotes;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HexFormat;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;

/** Reverse OTP sisi Keycloak (ADR-037, CR-062): skenario positif dan negatif tanpa Keycloak. */
class ReverseEngineTest {
    static final String RV_TOKEN = "RS-3333333333";
    static final String CHALLENGE = "0193b7a2-0000-7000-8000-00000000c0de";
    static final byte[] SALT = Fixtures.bytes(16, 7);

    /** Relay tiruan reverse: mencatat permintaan, jawaban status dapat diatur. */
    static final class FakeReverseRelay implements RelayClient {
        final List<ReverseRequest> created = new ArrayList<>();
        final List<String> statusBindings = new ArrayList<>();
        final List<String[]> simulated = new ArrayList<>();
        ReverseResponse next;
        StatusResponse status = new Pending();

        FakeReverseRelay(String mode) {
            next = new ReverseIssued(CHALLENGE, RV_TOKEN, SALT, "k1", 300, "7890", mode);
        }

        @Override
        public Response create(String idempotencyKey, Request request) {
            return new Failed("tidak dipakai");
        }

        @Override
        public ReverseResponse createReverse(ReverseRequest r) {
            created.add(r);
            return next;
        }

        @Override
        public StatusResponse status(String challengeId, String binding) {
            statusBindings.add(binding);
            return status;
        }

        @Override
        public boolean simulate(String sender, String text) {
            simulated.add(new String[] {sender, text});
            return true;
        }
    }

    private final MapNotes notes = new MapNotes();

    private static ReverseSettings.Parsed reverse(String number, DeployEnv env) {
        Map<String, String> m = new HashMap<>();
        m.put("factor-mode", "reverse");
        if (number != null) {
            m.put("wa-business-number", number);
        }
        return ReverseSettings.parse(m::get, env);
    }

    private ReverseEngine engine(FakeReverseRelay relay, String deployEnv) {
        return new ReverseEngine(Fixtures.parsed(deployEnv), reverse("6281100000000", DeployEnv.parse(deployEnv)), relay,
                new SecureRandom());
    }

    private static byte[] proof(String token) {
        ChallengeMac.Fields f = new ChallengeMac.Fields(SALT, CHALLENGE, "korporat", Fixtures.ACCOUNT, "login",
                Fixtures.PHONE);
        return ChallengeMac.sign(Fixtures.KEY, f, ReverseEngine.PROOF_PREFIX + token);
    }

    @Test
    void startStoresRecordAndSendsOnlyBindingHash() throws Exception {
        FakeReverseRelay relay = new FakeReverseRelay("simulator");
        ReverseEngine e = engine(relay, "local");
        ReverseEngine.Started s = assertInstanceOf(ReverseEngine.Started.class, e.start(Fixtures.subject(), notes, T0));
        assertTrue(s.record().simulator());
        RelayClient.ReverseRequest sent = relay.created.get(0);
        assertEquals(Fixtures.PHONE, sent.expectedSender());
        ReverseRecord rec = ReverseRecord.decode(notes.get(ReverseEngine.NOTE));
        assertNotNull(rec);
        byte[] h = MessageDigest.getInstance("SHA-256").digest(rec.binding());
        assertEquals(HexFormat.of().formatHex(h), sent.bindingSha256());
        assertFalse(sent.bindingSha256().equals(rec.bindingHex()));
        assertFalse(sent.toString().contains(Fixtures.PHONE));
        assertFalse(rec.toString().contains(RV_TOKEN));
    }

    @Test
    void verifiedWithValidProofSucceedsOnce() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "production");
        e.start(Fixtures.subject(), notes, T0);
        assertEquals(ReverseEngine.Check.PENDING, e.check(Fixtures.subject(), notes, T0 + 1_000));
        relay.status = new RelayClient.Verified(proof(RV_TOKEN), "k1");
        assertEquals(ReverseEngine.Check.VERIFIED, e.check(Fixtures.subject(), notes, T0 + 2_000));
        assertNull(notes.get(ReverseEngine.NOTE));
        assertEquals(ReverseEngine.Check.NO_CHALLENGE, e.check(Fixtures.subject(), notes, T0 + 3_000));
        assertEquals(relay.statusBindings.get(0), relay.statusBindings.get(1));
    }

    @Test
    void verifiedWithWrongProofIsRejected() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "production");
        e.start(Fixtures.subject(), notes, T0);
        // Bukti mode keluar (tanpa awalan rv1:), token lain, atau kunci lain: semuanya ditolak.
        for (byte[] bad : new byte[][] {
            ChallengeMac.sign(Fixtures.KEY, new ChallengeMac.Fields(SALT, CHALLENGE, "korporat", Fixtures.ACCOUNT,
                    "login", Fixtures.PHONE), RV_TOKEN),
            proof("RS-23456789AC"), new byte[32]
        }) {
            notes.m.clear();
            e.start(Fixtures.subject(), notes, T0 + 60_000L * relay.created.size());
            relay.status = new RelayClient.Verified(bad, "k1");
            assertEquals(ReverseEngine.Check.PROOF_INVALID,
                    e.check(Fixtures.subject(), notes, T0 + 60_000L * relay.created.size() + 1));
            assertNull(notes.get(ReverseEngine.NOTE));
        }
    }

    @Test
    void proofForOtherSubjectIsRejected() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "production");
        e.start(Fixtures.subject(), notes, T0);
        relay.status = new RelayClient.Verified(proof(RV_TOKEN), "k1");
        OtpEngine.Subject other = new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, Fixtures.OTHER_PHONE, Purpose.LOGIN);
        assertEquals(ReverseEngine.Check.PROOF_INVALID, e.check(other, notes, T0 + 1));
    }

    @Test
    void mismatchAndClosedRemoveRecord() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "production");
        e.start(Fixtures.subject(), notes, T0);
        relay.status = new RelayClient.Closed("mismatch");
        assertEquals(ReverseEngine.Check.MISMATCH, e.check(Fixtures.subject(), notes, T0 + 1));
        assertNull(notes.get(ReverseEngine.NOTE));
        e.start(Fixtures.subject(), notes, T0 + 31_000);
        relay.status = new RelayClient.Closed("expired");
        assertEquals(ReverseEngine.Check.CLOSED, e.check(Fixtures.subject(), notes, T0 + 31_001));
    }

    @Test
    void expiredLocallyEvenIfRelayPending() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "production");
        e.start(Fixtures.subject(), notes, T0);
        assertEquals(ReverseEngine.Check.CLOSED, e.check(Fixtures.subject(), notes, T0 + 300_000));
    }

    @Test
    void verifiedAfterLocalExpiryIsClosed() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "production");
        e.start(Fixtures.subject(), notes, T0);
        relay.status = new RelayClient.Verified(proof(RV_TOKEN), "k1");
        assertEquals(ReverseEngine.Check.CLOSED, e.check(Fixtures.subject(), notes, T0 + 300_000));
        assertNull(notes.get(ReverseEngine.NOTE));
    }

    @Test
    void relayFailureKeepsRecordUntilExpiry() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "production");
        e.start(Fixtures.subject(), notes, T0);
        relay.status = new RelayClient.Failed("timeout");
        assertEquals(ReverseEngine.Check.RELAY_FAILED, e.check(Fixtures.subject(), notes, T0 + 1));
        assertNotNull(notes.get(ReverseEngine.NOTE));
    }

    @Test
    void simulatorRefusedInProductionAndSimulateDoesNotCallRelay() {
        FakeReverseRelay relay = new FakeReverseRelay("simulator");
        ReverseEngine e = engine(relay, "production");
        ReverseEngine.NotStarted n = assertInstanceOf(ReverseEngine.NotStarted.class,
                e.start(Fixtures.subject(), notes, T0));
        assertEquals(OtpEngine.Unavailable.STATIC_IN_PRODUCTION, n.reason());
        assertNull(notes.get(ReverseEngine.NOTE));
        assertFalse(e.simulate(notes, "korporat", Fixtures.PHONE, null, T0));
        assertTrue(relay.simulated.isEmpty());
    }

    @Test
    void simulateBuildsCorrectMessageOnlyInDemo() {
        FakeReverseRelay relay = new FakeReverseRelay("simulator");
        ReverseEngine e = engine(relay, "staging");
        e.start(Fixtures.subject(), notes, T0);
        assertTrue(e.simulate(notes, "korporat", "0812-3456-7890", "", T0 + 1));
        assertTrue(relay.simulated.get(0)[1].contains(RV_TOKEN));
        assertTrue(e.simulate(notes, "korporat", "0812-3456-7890", "teks lain", T0 + 2));
        assertEquals("teks lain", relay.simulated.get(1)[1]);
        assertFalse(e.simulate(notes, "korporat", "x".repeat(33), "", T0 + 3));
    }

    @Test
    void providerModeNeverSimulates() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "local");
        e.start(Fixtures.subject(), notes, T0);
        assertFalse(e.simulate(notes, "korporat", Fixtures.PHONE, "", T0 + 1));
        assertTrue(relay.simulated.isEmpty());
    }

    @Test
    void restartCooldownAndFailures() {
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        ReverseEngine e = engine(relay, "production");
        e.start(Fixtures.subject(), notes, T0);
        assertInstanceOf(ReverseEngine.Cooldown.class, e.start(Fixtures.subject(), notes, T0 + 1_000));
        relay.next = new RelayClient.RateLimited();
        assertEquals(OtpEngine.Unavailable.RELAY_RATE_LIMITED,
                assertInstanceOf(ReverseEngine.NotStarted.class, e.start(Fixtures.subject(), notes, T0 + 30_000)).reason());
        relay.next = new RelayClient.ReverseIssued(CHALLENGE, "RS-0000000000", SALT, "k1", 300, "7890", "provider");
        assertEquals(OtpEngine.Unavailable.RESPONSE_INVALID,
                assertInstanceOf(ReverseEngine.NotStarted.class, e.start(Fixtures.subject(), notes, T0 + 60_000)).reason());
        relay.next = new RelayClient.ReverseIssued(CHALLENGE, RV_TOKEN, SALT, "k1", 300, "1111", "provider");
        assertEquals(OtpEngine.Unavailable.RESPONSE_INVALID,
                assertInstanceOf(ReverseEngine.NotStarted.class, e.start(Fixtures.subject(), notes, T0 + 90_000)).reason());
        relay.next = new RelayClient.ReverseIssued(CHALLENGE, RV_TOKEN, SALT, "k9", 300, "7890", "provider");
        assertEquals(OtpEngine.Unavailable.UNKNOWN_KEY_ID,
                assertInstanceOf(ReverseEngine.NotStarted.class, e.start(Fixtures.subject(), notes, T0 + 120_000)).reason());
    }

    @Test
    void messageAndLink() {
        String m = ReverseEngine.message(Purpose.LOGIN, "korporat", RV_TOKEN);
        assertTrue(m.contains(RV_TOKEN) && m.contains("Ruang Sehat Korporat") && m.contains("permintaan orang lain"));
        assertTrue(ReverseEngine.message(Purpose.RESET, "pasien", RV_TOKEN).contains("mengatur ulang password"));
        String link = ReverseEngine.link("6281100000000", "Kode: RS-23 & x");
        assertEquals("https://wa.me/6281100000000?text=Kode%3A%20RS-23%20%26%20x", link);
        assertNull(ReverseEngine.link(null, m));
        assertNull(ReverseEngine.link("+6281100000000", m));
    }

    @ParameterizedTest
    @ValueSource(strings = {"Reverse", "both", "", " reverse"})
    void invalidFactorModeFailsClosed(String v) {
        Map<String, String> m = new HashMap<>();
        m.put("factor-mode", v);
        assertInstanceOf(ReverseSettings.Invalid.class, ReverseSettings.parse(m::get, DeployEnv.LOCAL));
        ReverseEngine e = new ReverseEngine(Fixtures.parsed("local"), ReverseSettings.parse(m::get, DeployEnv.LOCAL),
                new FakeReverseRelay("provider"), new SecureRandom());
        assertTrue(e.enabled());
        assertEquals(OtpEngine.Unavailable.CONFIG_INVALID,
                assertInstanceOf(ReverseEngine.NotStarted.class, e.start(Fixtures.subject(), notes, T0)).reason());
    }

    @Test
    void settingsDefaultsAndBusinessNumber() {
        Map<String, String> m = new HashMap<>();
        ReverseSettings.Ok ok = assertInstanceOf(ReverseSettings.Ok.class, ReverseSettings.parse(m::get, DeployEnv.PRODUCTION));
        assertEquals(ReverseSettings.Mode.OUTBOUND, ok.settings().mode());
        m.put("factor-mode", "reverse");
        // Production tanpa nomor bisnis: tidak sah. Demo: boleh (panel simulator).
        assertInstanceOf(ReverseSettings.Invalid.class, ReverseSettings.parse(m::get, DeployEnv.PRODUCTION));
        assertInstanceOf(ReverseSettings.Ok.class, ReverseSettings.parse(m::get, DeployEnv.STAGING));
        for (String bad : new String[] {"+6281100000000", "081100000000", "62811", "62811000000000000"}) {
            m.put("wa-business-number", bad);
            assertInstanceOf(ReverseSettings.Invalid.class, ReverseSettings.parse(m::get, DeployEnv.LOCAL), bad);
        }
        m.put("wa-business-number", "6281100000000");
        assertFalse(ReverseSettings.parse(m::get, DeployEnv.PRODUCTION).toString().contains("62811"));
    }

    @Test
    void recordRoundTripAndCorruption() {
        ReverseRecord r = new ReverseRecord(CHALLENGE, RV_TOKEN, SALT, Fixtures.bytes(32, 3), "k1", T0, Purpose.RESET, true);
        assertEquals(r, ReverseRecord.decode(r.encode()));
        String enc = r.encode();
        for (String bad : new String[] {
            enc.replace("rv1;", "rv2;"), enc.replace(RV_TOKEN, "RS-333333333"), enc.replace(";sim", ";x"),
            enc + ";", enc.replace(";reset;", ";lain;"), null, "x".repeat(500)
        }) {
            assertNull(ReverseRecord.decode(bad));
        }
    }

    @Test
    void httpParsingFollowsContract() {
        Optional<String> json = Optional.of("application/json");
        String ok = "{\"challenge_id\":\"" + CHALLENGE + "\",\"token\":\"" + RV_TOKEN + "\",\"salt\":\"AAAAAAAAAAAAAAAAAAAAAA==\","
                + "\"key_id\":\"k1\",\"expires_in_s\":300,\"sender_hint\":\"7890\",\"inbound_mode\":\"simulator\"}";
        assertInstanceOf(RelayClient.ReverseIssued.class, HttpRelayClient.parseReverse(201, json, bytes(ok)));
        assertInstanceOf(RelayClient.Failed.class,
                HttpRelayClient.parseReverse(201, json, bytes(ok.replace("}", ",\"x\":1}"))));
        assertInstanceOf(RelayClient.Failed.class, HttpRelayClient.parseReverse(201, Optional.of("text/plain"), bytes(ok)));
        assertInstanceOf(RelayClient.Rejected.class,
                HttpRelayClient.parseReverse(422, json, bytes("{\"error\":\"rejected\"}")));
        assertInstanceOf(RelayClient.Failed.class, HttpRelayClient.parseReverse(404, json, bytes("{}")));
        assertInstanceOf(RelayClient.Pending.class,
                HttpRelayClient.parseStatus(200, json, bytes("{\"state\":\"pending\",\"expires_in_s\":10}")));
        assertEquals("mismatch", assertInstanceOf(RelayClient.Closed.class,
                HttpRelayClient.parseStatus(200, json, bytes("{\"state\":\"closed\",\"reason\":\"mismatch\"}"))).reason());
        assertInstanceOf(RelayClient.Verified.class, HttpRelayClient.parseStatus(200, json,
                bytes("{\"state\":\"verified\",\"proof\":\"AAAA\",\"key_id\":\"k1\"}")));
        assertInstanceOf(RelayClient.Failed.class,
                HttpRelayClient.parseStatus(200, json, bytes("{\"state\":\"verified\"}")));
        assertInstanceOf(RelayClient.Failed.class, HttpRelayClient.parseStatus(401, json, bytes("{}")));
    }

    private static byte[] bytes(String s) {
        return s.getBytes(StandardCharsets.UTF_8);
    }
}
