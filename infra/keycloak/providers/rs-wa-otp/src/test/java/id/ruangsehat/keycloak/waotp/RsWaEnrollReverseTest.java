package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertTrue;

import id.ruangsehat.keycloak.waotp.ReverseEngineTest.FakeReverseRelay;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.Test;
import org.keycloak.common.util.Time;

/**
 * rs-wa-enroll mode reverse (ADR-037 butir 2, CR-062 R4, TD-771): nomor yang didaftarkan dibuktikan dengan pesan
 * WhatsApp yang dikirim DARI nomor itu; pengirim wajib sama persis dengan nomor itu ({@code [USER]} 2026-12-19 10:18).
 * Skenario negatif: pengirim lain, kedaluwarsa, dipakai ulang, tantangan sesi lain, nomor pending berganti, terkunci,
 * tautan kedaluwarsa, simulator di production, dan jalur kode keluar tidak dapat dipakai di mode reverse.
 */
class RsWaEnrollReverseTest {
    private static final String ID = RsWaEnrollActionFactory.ID;
    private static final String UP = EnrollMode.UPDATE_PASSWORD;

    private final EnrollHarness h = new EnrollHarness();
    /** Relay mode keluar: tidak boleh dipanggil sama sekali di mode reverse. */
    private final Fixtures.FakeRelay outbound = new Fixtures.FakeRelay();
    private FakeReverseRelay relay = new FakeReverseRelay("simulator");
    private RsWaEnrollAction action = action("local", "reverse");

    @AfterEach
    void resetClock() {
        Time.setOffset(0);
    }

    private RsWaEnrollAction action(String env, String mode) {
        Map<String, String> m = new HashMap<>();
        if (mode != null) {
            m.put("factor-mode", mode);
        }
        m.put("wa-business-number", "6281100000000");
        ReverseEngine rv = new ReverseEngine(Fixtures.parsed(env), ReverseSettings.parse(m::get, DeployEnv.parse(env)), relay,
                new SecureRandom());
        return new RsWaEnrollAction(new OtpEngine(Fixtures.parsed(env), outbound, new SecureRandom()), rv, h.notifier,
                h.events);
    }

    // ------------------------------------------------------------------------------------------- jalur sukses

    @Test
    void typedNumberIsBoundOnlyAfterMessageFromThatNumber() {
        activationReady();
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "0812-3456-7890");
        action.processAction(h.ctx);
        assertEquals(1, relay.created.size());
        RelayClient.ReverseRequest r = relay.created.get(0);
        assertSame(Purpose.ENROLL, r.purpose());
        assertEquals(Fixtures.PHONE, r.expectedSender(), "pengirim yang diharapkan = nomor yang sedang didaftarkan");
        assertEquals("korporat", r.realm());
        assertEquals(Fixtures.ACCOUNT, r.accountRef());
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE_PENDING), "nomor diketik disimpan sesudah relay menerima");
        assertNull(h.attrs.get(WaUser.ATTR_PHONE), "belum faktor sebelum pesan dari nomor itu diterima");
        assertKirimPage(true);
        assertEquals("7890", attributes().get("rsWaHint"));
        String link = (String) attributes().get("rsWaRvTautan");
        assertTrue(link.startsWith("https://wa.me/6281100000000?text="), link);
        assertTrue(link.contains("mendaftarkan%20nomor%20WhatsApp%20ini"), "teks enroll ADR-037 butir 3");
        assertTrue(outbound.requests.isEmpty(), "tidak ada kode keluar di mode reverse");

        // Pemeriksaan otomatis (kiriman tanpa tombol) sebelum pesan masuk: tetap menunggu, tanpa pesan.
        h.post();
        action.processAction(h.ctx);
        assertKirimPage(true);
        assertNull(h.formRec.last("setInfo"));
        // "Saya sudah mengirim" sebelum pesan masuk: info belum diterima.
        h.post("login", "1");
        action.processAction(h.ctx);
        assertEquals(ReverseForm.MSG_PENDING, h.formRec.last("setInfo")[0]);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));

        // Panel simulator (local): pesan enroll disusun dari catatan sesi, lalu relay menjawab verified dengan bukti.
        h.post(ReverseForm.PARAM_SIMULATE, "1", ReverseForm.PARAM_SIM_SENDER, "081234567890");
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        action.processAction(h.ctx);
        assertEquals(1, relay.simulated.size());
        assertTrue(relay.simulated.get(0)[1].contains("mendaftarkan nomor WhatsApp ini"));
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE));
        assertNull(h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        assertEquals(List.of("7890|aktivasi"), h.notifier.calls);
        assertEquals(List.of("activation"), h.events.bound);
        assertEquals("offer", h.step());
        assertNull(h.notes.get(ReverseEngine.NOTE), "tantangan sekali pakai");
        assertNoFullPhoneOrTokenOutsideLink();
    }

    @Test
    void prefilledPendingNumberIsTheExpectedSender() {
        activationReady();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        action.requiredActionChallenge(h.ctx);
        assertEquals("confirm", h.step());
        assertEquals(Boolean.TRUE, h.lastAttribute(RsWaEnrollAction.ATTR_REVERSE)[1], "label langkah mode reverse");
        assertTrue(relay.created.isEmpty(), "membuka halaman tidak membuat tantangan");
        h.post(RsWaEnrollAction.PARAM_SEND, "1");
        action.processAction(h.ctx);
        assertEquals(Fixtures.PHONE, relay.created.get(0).expectedSender());
        assertKirimPage(true);
        // Muat ulang: halaman kirim yang sama, tanpa tantangan baru.
        action.requiredActionChallenge(h.ctx);
        assertKirimPage(true);
        assertEquals(1, relay.created.size());
    }

    /** Pemulihan nomor (ADR-032 butir 7.3): password saat ini dulu, lalu nomor baru dibuktikan dengan pesan dari nomor itu. */
    @Test
    void recoveryBindsNewNumberAfterPasswordAndMessage() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.OTHER_PHONE);
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "niat-1");
        h.link(ID);
        action.evaluateTriggers(h.ctx);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertEquals("password", h.step(), "tanpa password saat ini tidak ada tantangan");
        assertTrue(relay.created.isEmpty());
        h.post(RsWaEnrollAction.PARAM_PASSWORD, EnrollHarness.PASSWORD);
        action.processAction(h.ctx);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertEquals(Fixtures.PHONE, relay.created.get(0).expectedSender(), "pengirim = nomor baru, bukan nomor lama");
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE));
        assertNull(h.attrs.get(WaUser.ATTR_RESET_PENDING));
        assertEquals(List.of("7890|pemulihan"), h.notifier.calls);
    }

    // --------------------------------------------------------------------------------------------- negatif

    @Test
    void wrongSenderClosesCountsBruteForceAndDoesNotBind() {
        sentToPending();
        relay.status = new RelayClient.Closed("mismatch");
        h.post(ReverseForm.PARAM_SIMULATE, "1", ReverseForm.PARAM_SIM_SENDER, "081298765432");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        assertEquals(Set.of("otp"), h.protectorRec.last("failedLogin")[4], "dihitung per akun, kategori otp");
        assertEquals(List.of("invalid_user_credentials|reverse_mismatch"), h.events.errors);
        assertUniformInvalid();
        assertKirimPage(false);
        assertNull(h.notes.get(ReverseEngine.NOTE));
        // Kiriman berikutnya (dari nomor benar) tanpa tantangan baru tidak mengikat apa pun.
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals(1, relay.statusBindings.size(), "tanpa catatan relay tidak ditanya");
    }

    @Test
    void expiredIsUniformAndNotCounted() {
        sentToPending();
        Time.setOffset(301);
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE), "bukti yang datang sesudah umur habis tidak diterima");
        assertFalse(h.protectorRec.called("failedLogin"));
        assertUniformInvalid();
        assertKirimPage(false);
    }

    @Test
    void closedByRelayIsUniformAndNotCounted() {
        for (String reason : List.of("expired", "superseded", "exhausted", "unknown")) {
            h.notes.remove(ReverseEngine.NOTE_LAST_START);
            sentToPending();
            relay.status = new RelayClient.Closed(reason);
            h.post("login", "1");
            action.processAction(h.ctx);
            assertUniformInvalid();
        }
        assertFalse(h.protectorRec.called("failedLogin"));
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
    }

    @Test
    void verifiedIsUsedOnceAndReplayDoesNothing() {
        sentToPending();
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertEquals("offer", h.step());
        // Kiriman ulang bukti yang sama: sesi sudah di langkah tawaran; tidak mengikat ulang, tidak ke relay lagi.
        h.post("login", "1");
        action.processAction(h.ctx);
        assertEquals(1, h.notifier.calls.size());
        assertEquals(1, relay.statusBindings.size());
        assertEquals("offer", h.step());
    }

    /** Tantangan sesi lain: catatan sesi ini tidak ada, jadi bukti apa pun tidak pernah ditanyakan atau diterima. */
    @Test
    void challengeOfAnotherSessionIsNotAccepted() {
        activationReady();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertTrue(relay.statusBindings.isEmpty());
        assertUniformInvalid();
        // Catatan sesi milik sesi lain yang disalin (pengikat salah): relay menjawab closed unknown.
        sentToPendingAgain();
        relay.status = new RelayClient.Closed("unknown");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
    }

    /** Bukti mengikat nomor: nomor pending diganti di tab lain sesudah tantangan dibuat = bukti tidak sah, tidak diikat. */
    @Test
    void proofIsBoundToTheNumberOfTheChallenge() {
        sentToPending();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.OTHER_PHONE);
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals(List.of("invalid_user_credentials|reverse_proof_invalid"), h.events.errors);
        assertEquals(1, h.count(h.protectorRec, "failedLogin"));
    }

    @Test
    void lockedAccountNeitherStartsNorChecks() {
        sentToPending();
        h.locked = true;
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE), "bukti sah pun ditolak saat terkunci");
        assertNull(h.notes.get(ReverseEngine.NOTE));
        assertTrue(relay.statusBindings.isEmpty());
        assertEquals(RsWaEnrollAction.MSG_LOCKED, h.formRec.last("setError")[0]);
        Time.setOffset(31);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081298765432");
        action.processAction(h.ctx);
        assertEquals(1, relay.created.size(), "tidak ada tantangan saat terkunci");
    }

    @Test
    void linkExpiredNeitherStartsNorBinds() {
        activationReady();
        h.tokenKey(Fixtures.ACCOUNT, (Time.currentTimeMillis() / 1000) - 1L);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertTrue(relay.created.isEmpty());
        assertEquals(RsWaEnrollAction.MSG_LINK_EXPIRED, h.formRec.last("setError")[0]);
        // Tantangan dibuat sebelum tautan kedaluwarsa: bukti sah sesudahnya tidak mengikat.
        h.formRec.calls.clear();
        h.tokenKey(Fixtures.ACCOUNT, (Time.currentTimeMillis() / 1000) + 3600L);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        h.tokenKey(Fixtures.ACCOUNT, (Time.currentTimeMillis() / 1000) - 1L);
        relay.status = new RelayClient.Verified(proof(Fixtures.PHONE), "k1");
        h.post("login", "1");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertTrue(h.notifier.calls.isEmpty());
    }

    @Test
    void restartHasCooldownThenCreatesNewChallengeForPendingNumber() {
        sentToPending();
        h.post(ReverseForm.PARAM_RESTART, "1");
        action.processAction(h.ctx);
        assertEquals(1, relay.created.size());
        assertEquals(ReverseForm.MSG_WAIT, h.formRec.last("setInfo")[0]);
        assertKirimPage(true);
        Time.setOffset(31);
        h.post(ReverseForm.PARAM_RESTART, "1");
        action.processAction(h.ctx);
        assertEquals(2, relay.created.size());
        assertEquals(Fixtures.PHONE, relay.created.get(1).expectedSender());
        assertKirimPage(true);
    }

    @Test
    void notStartedFailsClosedWithoutStoringTypedNumber() {
        activationReady();
        relay.next = new RelayClient.RateLimited();
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        assertEquals("input", h.step());
        assertEquals(ReverseForm.MSG_NOT_STARTED, h.formRec.last("setError")[0]);
        assertEquals(List.of("rs_wa_otp_not_sent|not_sent_reverse_relay_rate_limited"), h.events.errors);
    }

    @Test
    void outboundCodePathIsNeverUsedInReverseMode() {
        sentToPending();
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        h.post(RsWaEnrollAction.PARAM_RESEND, "1");
        action.processAction(h.ctx);
        assertTrue(outbound.requests.isEmpty());
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
    }

    @Test
    void simulatorIsRefusedInProduction() {
        relay = new FakeReverseRelay("simulator");
        action = action("production", "reverse");
        activationReady();
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        assertEquals(List.of("rs_wa_otp_not_sent|not_sent_reverse_static_in_production"), h.events.errors);
        // Penyedia nyata di production: panel simulator tidak dirender, dan kiriman simulate tidak diteruskan.
        relay = new FakeReverseRelay("provider");
        action = action("production", "reverse");
        h.notes.remove(ReverseEngine.NOTE_LAST_START);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertEquals(Boolean.FALSE, attributes().get("rsWaRvSimulator"));
        h.post(ReverseForm.PARAM_SIMULATE, "1", ReverseForm.PARAM_SIM_SENDER, "081234567890");
        action.processAction(h.ctx);
        assertTrue(relay.simulated.isEmpty());
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
    }

    // --------------------------------------------------------------------------------- mode keluar tetap

    @Test
    void outboundModeIsUnchanged() {
        for (String mode : new String[] {null, "outbound"}) {
            outbound.requests.clear();
            h.notes.clear();
            h.attrs.clear();
            action = action("local", mode);
            activationReady();
            h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
            action.processAction(h.ctx);
            assertEquals(1, outbound.requests.size());
            assertEquals("code", h.step());
            assertEquals(RsWaEnrollAction.TEMPLATE, h.formRec.last("createForm")[0]);
            assertEquals(Boolean.FALSE, h.lastAttribute(RsWaEnrollAction.ATTR_REVERSE)[1]);
            h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
            action.processAction(h.ctx);
            assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE));
        }
        assertTrue(relay.created.isEmpty());
    }

    @Test
    void factoryWithoutOtpFactoryHasNoReverseEngine() {
        assertNull(RsWaEnrollActionFactory.reverse(null));
    }

    // ------------------------------------------------------------------------------------------- bantu

    private void activationReady() {
        h.link("VERIFY_EMAIL", UP, ID);
        action.evaluateTriggers(h.ctx);
        h.sessionActions.remove("VERIFY_EMAIL");
        h.sessionActions.remove(UP);
    }

    private void sentToPending() {
        if (h.notes.get(RsWaEnrollAction.NOTE_MODE) == null) {
            activationReady();
        }
        sentToPendingAgain();
    }

    private void sentToPendingAgain() {
        int before = relay.created.size();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        h.post(RsWaEnrollAction.PARAM_SEND, "1");
        action.processAction(h.ctx);
        assertEquals(before + 1, relay.created.size());
        relay.status = new RelayClient.Pending();
    }

    private static byte[] proof(String phone) {
        ChallengeMac.Fields f = new ChallengeMac.Fields(ReverseEngineTest.SALT, ReverseEngineTest.CHALLENGE, "korporat",
                Fixtures.ACCOUNT, "enroll", phone);
        return ChallengeMac.sign(Fixtures.KEY, f, ReverseEngine.PROOF_PREFIX + ReverseEngineTest.RV_TOKEN);
    }

    /** Atribut formulir sejak render halaman terakhir (sesudah createForm sebelumnya). */
    private Map<String, Object> attributes() {
        Map<String, Object> out = new HashMap<>();
        int start = 0;
        for (int i = h.formRec.calls.size() - 2; i >= 0; i--) {
            if ("createForm".equals(h.formRec.calls.get(i))) {
                start = i + 1;
                break;
            }
        }
        for (int i = start; i < h.formRec.calls.size(); i++) {
            if ("setAttribute".equals(h.formRec.calls.get(i))) {
                Object[] a = h.formRec.args.get(i);
                out.put((String) a[0], a[1]);
            }
        }
        return out;
    }

    private void assertKirimPage(boolean active) {
        assertEquals(ReverseForm.TEMPLATE, h.formRec.last("createForm")[0]);
        Map<String, Object> a = attributes();
        assertEquals("kirim", a.get(RsWaEnrollAction.ATTR_STEP));
        assertEquals("enroll", a.get(RsWaEnrollAction.ATTR_RV_PURPOSE));
        assertEquals(active, a.get("rsWaRvAktif"));
    }

    private void assertUniformInvalid() {
        Object[] e = h.formRec.last("setError");
        assertEquals(ReverseForm.MSG_INVALID, e[0]);
        assertEquals("[7890]", Arrays.deepToString((Object[]) e[1]), "hanya empat digit terakhir, tanpa penyebab");
    }

    private void assertNoFullPhoneOrTokenOutsideLink() {
        for (int i = 0; i < h.formRec.calls.size(); i++) {
            Object[] a = h.formRec.args.get(i);
            String s = Arrays.deepToString(a);
            assertFalse(s.contains("81234567890") || s.contains("81298765432"), "formulir memuat nomor lengkap: " + s);
            if (!(a.length > 0 && "rsWaRvTautan".equals(a[0]))) {
                assertFalse(s.contains(ReverseEngineTest.RV_TOKEN), "token di luar tautan: " + s);
            }
        }
        String ev = String.join(" ", h.events.errors) + String.join(" ", h.notifier.calls);
        assertFalse(ev.contains("81234567890") || ev.contains(ReverseEngineTest.RV_TOKEN), ev);
    }
}
