package id.ruangsehat.keycloak.waotp;

import static id.ruangsehat.keycloak.waotp.Fixtures.CODE;
import static id.ruangsehat.keycloak.waotp.Fixtures.SESSION;
import static id.ruangsehat.keycloak.waotp.Fixtures.T0;
import static id.ruangsehat.keycloak.waotp.Fixtures.TAB;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import id.ruangsehat.keycloak.waotp.Fixtures.FakeRelay;
import id.ruangsehat.keycloak.waotp.Fixtures.MapNotes;
import java.security.SecureRandom;
import java.util.Map;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.NullSource;
import org.junit.jupiter.params.provider.ValueSource;

class OtpEngineTest {
    private final FakeRelay relay = new FakeRelay();
    private final MapNotes notes = new MapNotes();

    private OtpEngine engine(String deployEnv) {
        return new OtpEngine(Fixtures.parsed(deployEnv), relay, new SecureRandom());
    }

    private OtpEngine.SendResult send(OtpEngine e, long now) {
        return e.send(Fixtures.subject(), notes, SESSION, TAB, now);
    }

    private OtpEngine.Verify verify(OtpEngine e, String code, long now) {
        return e.verify(Fixtures.subject(), notes, code, now);
    }

    @Test
    void correctCodeSucceedsOnceAndRecordHoldsNoCodeOrPhone() {
        OtpEngine e = engine("local");
        OtpEngine.Sent s = assertInstanceOf(OtpEngine.Sent.class, send(e, T0));
        assertEquals("7890", s.hint());
        assertEquals(300, s.expiresInS());
        String rec = notes.get(OtpEngine.NOTE_CHALLENGE);
        assertFalse(rec.contains(CODE));
        assertFalse(rec.contains("7890"));
        assertFalse(rec.contains(Fixtures.ACCOUNT));
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, CODE, T0 + 1_000));
        assertNull(notes.get(OtpEngine.NOTE_CHALLENGE));
    }

    @Test
    void codeInputIsNormalized() {
        OtpEngine e = engine("local");
        send(e, T0);
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, " k7p2qx ", T0));
    }

    @Test
    void replayAfterSuccessIsRejected() {
        OtpEngine e = engine("local");
        send(e, T0);
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, CODE, T0));
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, verify(e, CODE, T0));
    }

    @Test
    void wrongCodeCountsAndCorrectCodeStillWorksBeforeLimit() {
        OtpEngine e = engine("local");
        send(e, T0);
        for (int i = 1; i < OtpPolicy.MAX_FAILURES_PER_CODE; i++) {
            assertEquals(OtpEngine.Verify.WRONG, verify(e, "AAAAAA", T0));
            assertEquals(i, ChallengeRecord.decode(notes.get(OtpEngine.NOTE_CHALLENGE)).failures());
        }
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, CODE, T0));
    }

    @Test
    void fifthWrongCodeDiscardsChallenge() {
        OtpEngine e = engine("local");
        send(e, T0);
        for (int i = 1; i < OtpPolicy.MAX_FAILURES_PER_CODE; i++) {
            verify(e, "AAAAAA", T0);
        }
        assertEquals(OtpEngine.Verify.EXHAUSTED, verify(e, "AAAAAA", T0));
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, verify(e, CODE, T0));
    }

    @ParameterizedTest
    @NullSource
    @ValueSource(strings = {"", "K7P2Q", "K7P2QXX", "K7P2Q!", "K7P2QX\u0000", "１２３４５６"})
    void malformedCodeIsWrongAttempt(String input) {
        OtpEngine e = engine("local");
        send(e, T0);
        assertEquals(OtpEngine.Verify.WRONG, verify(e, input, T0));
    }

    @Test
    void expiredAtExactBoundary() {
        OtpEngine e = engine("local");
        send(e, T0);
        long exp = T0 + 300_000;
        assertEquals(OtpEngine.Verify.EXPIRED, verify(e, CODE, exp));
        assertNull(notes.get(OtpEngine.NOTE_CHALLENGE));
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, verify(e, CODE, T0));
    }

    @Test
    void lastMillisecondBeforeExpiryAccepted() {
        OtpEngine e = engine("local");
        send(e, T0);
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, CODE, T0 + 299_999));
    }

    @Test
    void relayRemainingLifetimeIsHonoured() {
        relay.expiresInS = 10;
        OtpEngine e = engine("local");
        send(e, T0);
        assertEquals(OtpEngine.Verify.EXPIRED, verify(e, CODE, T0 + 10_000));
    }

    @Test
    void macIsBoundToRecipientAccountAndPurpose() {
        OtpEngine e = engine("local");
        send(e, T0);
        OtpEngine.Subject otherPhone = new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, Fixtures.OTHER_PHONE, Purpose.LOGIN);
        assertEquals(OtpEngine.Verify.WRONG, e.verify(otherPhone, notes, CODE, T0));
        OtpEngine.Subject otherAccount =
                new OtpEngine.Subject("korporat", "0193b7a2-5c1e-7d4f-8a90-1b2c3d4e5f61", Fixtures.PHONE, Purpose.LOGIN);
        assertEquals(OtpEngine.Verify.WRONG, e.verify(otherAccount, notes, CODE, T0));
        OtpEngine.Subject reset = new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.RESET);
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, e.verify(reset, notes, CODE, T0));
    }

    // trace: CR-048 B48-T2 (KEPUTUSAN-1340): realm pasien dilayani dan realm ikut MAC; tantangan satu realm tidak lolos
    // di realm lain walau akun, nomor, dan kode sama
    @Test
    void pasienRealmIsServedAndMacIsBoundToRealm() {
        OtpEngine e = engine("local");
        OtpEngine.Subject pasien = new OtpEngine.Subject("pasien", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN);
        assertInstanceOf(OtpEngine.Sent.class, e.send(pasien, notes, SESSION, TAB, T0));
        assertEquals("pasien", relay.requests.get(0).realm());
        OtpEngine.Subject korporat = new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN);
        assertEquals(OtpEngine.Verify.WRONG, e.verify(korporat, notes, CODE, T0));
        assertEquals(OtpEngine.Verify.SUCCESS, e.verify(pasien, notes, CODE, T0));
    }

    // trace: CR-048 B48-T4 (EN-17, KEPUTUSAN-1497): realm nakes dilayani sejak realm dibuat; tantangan nakes tidak lolos
    // di realm pasien walau akun, nomor, dan kode sama
    @Test
    void nakesRealmIsServedAndMacIsBoundToRealm() {
        OtpEngine e = engine("local");
        OtpEngine.Subject nakes = new OtpEngine.Subject("nakes", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN);
        assertInstanceOf(OtpEngine.Sent.class, e.send(nakes, notes, SESSION, TAB, T0));
        assertEquals("nakes", relay.requests.get(0).realm());
        OtpEngine.Subject pasien = new OtpEngine.Subject("pasien", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN);
        assertEquals(OtpEngine.Verify.WRONG, e.verify(pasien, notes, CODE, T0));
        assertEquals(OtpEngine.Verify.SUCCESS, e.verify(nakes, notes, CODE, T0));
    }

    @Test
    void macFromOtherKeyFails() {
        relay.key = Fixtures.PREV_KEY;
        OtpEngine e = engine("local");
        send(e, T0);
        assertEquals(OtpEngine.Verify.WRONG, verify(e, CODE, T0));
    }

    @Test
    void previousKeyAcceptedDuringRotation() {
        Map<String, String> o = Fixtures.options("local");
        o.put("mac-key-previous-id", "k0");
        o.put("mac-key-previous", Fixtures.PREV_KEY_B64);
        relay.keyId = "k0";
        relay.key = Fixtures.PREV_KEY;
        OtpEngine e = new OtpEngine(WaOtpSettings.parse(o::get), relay, new SecureRandom());
        assertInstanceOf(OtpEngine.Sent.class, send(e, T0));
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, CODE, T0));
    }

    @Test
    void keyRemovedAfterRotationInvalidatesChallenge() {
        Map<String, String> o = Fixtures.options("local");
        o.put("mac-key-previous-id", "k0");
        o.put("mac-key-previous", Fixtures.PREV_KEY_B64);
        relay.keyId = "k0";
        relay.key = Fixtures.PREV_KEY;
        send(new OtpEngine(WaOtpSettings.parse(o::get), relay, new SecureRandom()), T0);
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, verify(engine("local"), CODE, T0));
    }

    @Test
    void unknownKeyIdRejected() {
        relay.keyId = "k9";
        OtpEngine.NotSent n = assertInstanceOf(OtpEngine.NotSent.class, send(engine("local"), T0));
        assertEquals(OtpEngine.Unavailable.UNKNOWN_KEY_ID, n.reason());
        assertNull(notes.get(OtpEngine.NOTE_CHALLENGE));
    }

    @Test
    void resendCooldownSkipsRelay() {
        OtpEngine e = engine("local");
        send(e, T0);
        OtpEngine.Cooldown c = assertInstanceOf(OtpEngine.Cooldown.class, send(e, T0 + 1_000));
        assertEquals(59, c.waitSeconds());
        assertEquals(1, relay.requests.size());
        assertInstanceOf(OtpEngine.Cooldown.class, send(e, T0 + 59_999));
        assertEquals(1, relay.requests.size());
    }

    @Test
    void resendAfterCooldownReplacesChallenge() {
        OtpEngine e = engine("local");
        send(e, T0);
        String first = notes.get(OtpEngine.NOTE_CHALLENGE);
        relay.code = "M3N4P5";
        assertInstanceOf(OtpEngine.Sent.class, send(e, T0 + 60_000));
        assertNotEquals(first, notes.get(OtpEngine.NOTE_CHALLENGE));
        assertEquals(OtpEngine.Verify.WRONG, verify(e, CODE, T0 + 60_000));
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, "M3N4P5", T0 + 60_000));
    }

    @Test
    void clockGoingBackwardsKeepsCooldown() {
        OtpEngine e = engine("local");
        send(e, T0);
        assertInstanceOf(OtpEngine.Cooldown.class, send(e, T0 - 120_000));
    }

    /** KEPUTUSAN-757 (a): dua kirim di sesi yang sama, termasuk sesudah resetFlow (catatan dihapus), beda kunci. */
    @Test
    void idempotencyKeysDifferPerSendIncludingAfterReset() {
        OtpEngine e = engine("local");
        send(e, T0);
        send(e, T0 + 60_000);
        notes.m.clear();
        send(e, T0 + 60_001);
        assertEquals(3, relay.keys.size());
        assertEquals(3, relay.keys.stream().distinct().count());
        for (String k : relay.keys) {
            assertTrue(k.matches("[0-9a-f]{64}"), "kunci idempotensi 64 hex huruf kecil");
        }
    }

    @Test
    void relayFailureGivesNoBypass() {
        relay.answer = r -> new RelayClient.Failed("transport");
        OtpEngine e = engine("local");
        OtpEngine.NotSent n = assertInstanceOf(OtpEngine.NotSent.class, send(e, T0));
        assertEquals(OtpEngine.Unavailable.RELAY_FAILED, n.reason());
        assertNull(notes.get(OtpEngine.NOTE_CHALLENGE));
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, verify(e, CODE, T0));
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, verify(e, "", T0));
    }

    /** K2 review 96090bc: relay gagal sementara memendekkan jeda menjadi 5 detik; klik ganda tetap tidak beruntun. */
    @Test
    void relayFailureShortensCooldown() {
        relay.answer = r -> new RelayClient.Failed("timeout");
        OtpEngine e = engine("local");
        assertInstanceOf(OtpEngine.NotSent.class, send(e, T0));
        OtpEngine.Cooldown c = assertInstanceOf(OtpEngine.Cooldown.class, send(e, T0 + 1_000));
        assertEquals(4, c.waitSeconds());
        assertInstanceOf(OtpEngine.Cooldown.class, send(e, T0 + 4_999));
        assertEquals(1, relay.requests.size());
        relay.answer = relay::issue;
        assertInstanceOf(OtpEngine.Sent.class, send(e, T0 + 5_000));
        assertEquals(2, relay.requests.size());
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, CODE, T0 + 5_000));
    }

    /** Ditolak (422) dan batas laju (429) tetap memakai jeda penuh 60 detik. */
    @Test
    void rejectedAndRateLimitedKeepFullCooldown() {
        relay.answer = r -> new RelayClient.Rejected();
        OtpEngine e = engine("local");
        send(e, T0);
        assertEquals(55, assertInstanceOf(OtpEngine.Cooldown.class, send(e, T0 + 5_000)).waitSeconds());
        notes.m.clear();
        relay.answer = r -> new RelayClient.RateLimited();
        send(e, T0);
        assertEquals(55, assertInstanceOf(OtpEngine.Cooldown.class, send(e, T0 + 5_000)).waitSeconds());
        assertEquals(2, relay.requests.size());
    }

    @Test
    void relayRejectedAndRateLimitedGiveNoChallenge() {
        relay.answer = r -> new RelayClient.Rejected();
        assertEquals(OtpEngine.Unavailable.RELAY_REJECTED,
                assertInstanceOf(OtpEngine.NotSent.class, send(engine("local"), T0)).reason());
        notes.m.clear();
        relay.answer = r -> new RelayClient.RateLimited();
        assertEquals(OtpEngine.Unavailable.RELAY_RATE_LIMITED,
                assertInstanceOf(OtpEngine.NotSent.class, send(engine("local"), T0)).reason());
        assertNull(notes.get(OtpEngine.NOTE_CHALLENGE));
    }

    @Test
    void failedResendKeepsPreviousChallenge() {
        OtpEngine e = engine("local");
        send(e, T0);
        relay.answer = r -> new RelayClient.Failed("timeout");
        assertInstanceOf(OtpEngine.NotSent.class, send(e, T0 + 60_000));
        assertEquals(OtpEngine.Verify.SUCCESS, verify(e, CODE, T0 + 60_000));
    }

    /** Penjaga lapis 2 (ADR-032 butir 4): deploy-env kosong, hilang, atau tidak dikenal = production. */
    @ParameterizedTest
    @NullSource
    @ValueSource(strings = {"", "production", "Production", "STAGING", "staging ", " local", "dev", "lokal", "test"})
    void staticSenderRefusedOutsideLocalAndStaging(String deployEnv) {
        OtpEngine.NotSent n = assertInstanceOf(OtpEngine.NotSent.class, send(engine(deployEnv), T0));
        assertEquals(OtpEngine.Unavailable.STATIC_IN_PRODUCTION, n.reason());
        assertNull(notes.get(OtpEngine.NOTE_CHALLENGE));
    }

    @ParameterizedTest
    @ValueSource(strings = {"local", "staging"})
    void staticSenderAllowedInLocalAndStaging(String deployEnv) {
        assertInstanceOf(OtpEngine.Sent.class, send(engine(deployEnv), T0));
    }

    @Test
    void whatsappSenderAllowedInProduction() {
        relay.mode = "whatsapp";
        assertInstanceOf(OtpEngine.Sent.class, send(engine(null), T0));
    }

    @ParameterizedTest
    @ValueSource(strings = {"", "STATIC", "sms", "email"})
    void unknownSenderModeRejected(String mode) {
        relay.mode = mode;
        assertEquals(OtpEngine.Unavailable.RESPONSE_INVALID,
                assertInstanceOf(OtpEngine.NotSent.class, send(engine("local"), T0)).reason());
    }

    /** KEPUTUSAN-757 (b): expires_in_s 0 berarti sudah kedaluwarsa. */
    @ParameterizedTest
    @ValueSource(longs = {0, -1, 301, Long.MAX_VALUE})
    void expiresOutsideContractRejected(long s) {
        relay.expiresInS = s;
        assertEquals(OtpEngine.Unavailable.RESPONSE_INVALID,
                assertInstanceOf(OtpEngine.NotSent.class, send(engine("local"), T0)).reason());
    }

    @Test
    void responseForAnotherNumberRejected() {
        relay.hint = "4321";
        assertEquals(OtpEngine.Unavailable.RESPONSE_INVALID,
                assertInstanceOf(OtpEngine.NotSent.class, send(engine("local"), T0)).reason());
    }

    @Test
    void malformedIssuedFieldsRejected() {
        relay.answer = r -> new RelayClient.Issued("BUKAN-UUID", new byte[16], new byte[32], "k1", 300, "static", "7890");
        assertEquals(OtpEngine.Unavailable.RESPONSE_INVALID,
                assertInstanceOf(OtpEngine.NotSent.class, send(engine("local"), T0)).reason());
        notes.m.clear();
        relay.answer = r -> new RelayClient.Issued("0193b7a2-5c1e-7d4f-8a90-1b2c3d4e5f60", new byte[15], new byte[32],
                "k1", 300, "static", "7890");
        assertEquals(OtpEngine.Unavailable.RESPONSE_INVALID,
                assertInstanceOf(OtpEngine.NotSent.class, send(engine("local"), T0)).reason());
    }

    @Test
    void invalidConfigNeverCallsRelay() {
        Map<String, String> o = Fixtures.options("local");
        o.remove("mac-key");
        OtpEngine e = new OtpEngine(WaOtpSettings.parse(o::get), relay, new SecureRandom());
        assertEquals(OtpEngine.Unavailable.CONFIG_INVALID,
                assertInstanceOf(OtpEngine.NotSent.class, send(e, T0)).reason());
        assertTrue(relay.requests.isEmpty());
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, verify(e, CODE, T0));
    }

    @Test
    void invalidSubjectNeverCallsRelay() {
        OtpEngine e = engine("local");
        for (OtpEngine.Subject s : new OtpEngine.Subject[] {
            // B48-T2: korporat dan pasien dilayani, B48-T4 (EN-17) menambah nakes; admin (TD-450), realm lain, dan
            // bentuk lain ditolak.
            new OtpEngine.Subject("admin", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN),
            new OtpEngine.Subject("Nakes", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN),
            new OtpEngine.Subject("rme", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN),
            new OtpEngine.Subject("master", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN),
            new OtpEngine.Subject("Pasien", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN),
            new OtpEngine.Subject(null, Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN),
            new OtpEngine.Subject("korporat", Fixtures.ACCOUNT.toUpperCase(java.util.Locale.ROOT), Fixtures.PHONE, Purpose.LOGIN),
            new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, null, Purpose.LOGIN),
            new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, "081234567890", Purpose.LOGIN),
            new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, Fixtures.PHONE, null),
        }) {
            notes.m.clear();
            assertEquals(OtpEngine.Unavailable.SUBJECT_INVALID,
                    assertInstanceOf(OtpEngine.NotSent.class, e.send(s, notes, SESSION, TAB, T0)).reason());
        }
        assertTrue(relay.requests.isEmpty());
    }

    /** Pemulihan menunggu: autentikator memberi Subject tanpa penerima; kode lama pun tidak dapat diterima. */
    @Test
    void subjectWithoutRecipientCannotVerifyExistingChallenge() {
        OtpEngine e = engine("local");
        send(e, T0);
        OtpEngine.Subject noPhone = new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, null, Purpose.LOGIN);
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, e.verify(noPhone, notes, CODE, T0));
    }

    @ParameterizedTest
    @ValueSource(strings = {"", "v1", "v2;x;y;z;k1;1;0;login", "garbage;;;;;;;"})
    void corruptRecordIsNoChallenge(String rec) {
        notes.set(OtpEngine.NOTE_CHALLENGE, rec);
        assertEquals(OtpEngine.Verify.NO_CHALLENGE, verify(engine("local"), CODE, T0));
        assertNull(notes.get(OtpEngine.NOTE_CHALLENGE));
    }

    @Test
    void corruptLastSentKeepsCooldown() {
        notes.set(OtpEngine.NOTE_LAST_SENT, "bukan-angka");
        assertInstanceOf(OtpEngine.Cooldown.class, send(engine("local"), T0));
        assertTrue(relay.requests.isEmpty());
    }

    @Test
    void relayRequestCarriesSubject() {
        send(engine("local"), T0);
        RelayClient.Request r = relay.requests.get(0);
        assertEquals(Fixtures.ACCOUNT, r.accountRef());
        assertEquals(Fixtures.PHONE, r.recipient());
        assertEquals(Purpose.LOGIN, r.purpose());
        assertFalse(r.toString().contains("7890"));
    }

    @Test
    void recordRoundTripAndToStringWithoutSecrets() {
        ChallengeRecord r = new ChallengeRecord("0193b7a2-5c1e-7d4f-8a90-1b2c3d4e5f60", Fixtures.bytes(16, 3),
                Fixtures.bytes(32, 4), "k1", T0, 2, Purpose.RESET);
        assertEquals(r, ChallengeRecord.decode(r.encode()));
        String s = r.toString();
        assertFalse(s.contains(java.util.Base64.getEncoder().encodeToString(Fixtures.bytes(32, 4))));
        assertFalse(s.contains(java.util.Base64.getEncoder().encodeToString(Fixtures.bytes(16, 3))));
    }
}
