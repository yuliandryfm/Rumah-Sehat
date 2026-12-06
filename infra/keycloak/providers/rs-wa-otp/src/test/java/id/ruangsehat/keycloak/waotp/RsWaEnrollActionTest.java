package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.security.SecureRandom;
import java.time.Instant;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.Set;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;
import org.keycloak.common.util.Time;
import org.keycloak.models.AuthenticatorConfigModel;
import org.keycloak.models.utils.FormMessage;

/** rs-wa-enroll (A32-T5): mode sesi tautan, pendaftaran nomor, kode, brute force, pemberitahuan, tawaran kode pemulihan. */
class RsWaEnrollActionTest {
    private static final String ID = RsWaEnrollActionFactory.ID;
    private static final String UP = EnrollMode.UPDATE_PASSWORD;
    private static final String WRONG = "ZZZZZZ";

    private final EnrollHarness h = new EnrollHarness();
    private final Fixtures.FakeRelay relay = new Fixtures.FakeRelay();
    private RsWaEnrollAction action = h.action(new OtpEngine(Fixtures.parsed("local"), relay, new SecureRandom()));

    @AfterEach
    void resetClock() {
        Time.setOffset(0);
    }

    // ------------------------------------------------------------------------------------------------ mode

    @ParameterizedTest(name = "{0}")
    @CsvSource({
        // nama, token pengguna, aksi sesi, aktif, pemulihan, terverifikasi, hasil
        "login biasa akun lengkap,false,'',true,false,true,NULL",
        "login biasa tanpa nomor (SSO),false,'',true,false,false,BLOCKED",
        "login biasa saat pemulihan (SSO),false,'',true,true,true,BLOCKED",
        "atur ulang password tanpa nomor,true,UPDATE_PASSWORD,true,false,false,BLOCKED",
        "tautan aktivasi,true,UPDATE_PASSWORD rs-wa-enroll,true,false,false,ACTIVATION",
        "tautan aktivasi akun sudah bernomor,true,UPDATE_PASSWORD rs-wa-enroll,true,false,true,BLOCKED",
        "tautan aktivasi saat pemulihan,true,UPDATE_PASSWORD rs-wa-enroll,true,true,true,BLOCKED",
        "tautan tanpa UPDATE_PASSWORD tanpa pemulihan,true,rs-wa-enroll,true,false,false,BLOCKED",
        "tautan pemulihan,true,rs-wa-enroll,true,true,false,RECOVERY",
        "tautan pemulihan akun nonaktif,true,rs-wa-enroll,false,true,false,BLOCKED",
        "tautan aktivasi akun nonaktif,true,UPDATE_PASSWORD rs-wa-enroll,false,false,false,BLOCKED",
        "aksi di sesi tanpa token,false,UPDATE_PASSWORD rs-wa-enroll,true,false,false,BLOCKED",
    })
    void modeTable(String name, boolean token, String actions, boolean enabled, boolean reset, boolean verified, String expected) {
        Set<String> a = actions.isBlank() ? Set.of() : Set.of(actions.split(" "));
        EnrollMode m = EnrollMode.decide(token, a, enabled, reset, verified);
        assertEquals("NULL".equals(expected) ? null : EnrollMode.valueOf(expected), m, name);
    }

    @Test
    void noteBelongsToOneUser() {
        assertSame(EnrollMode.ACTIVATION, EnrollMode.fromNote(EnrollMode.ACTIVATION.note("u1"), "u1"));
        assertSame(EnrollMode.BLOCKED, EnrollMode.fromNote(EnrollMode.ACTIVATION.note("u1"), "u2"));
        assertSame(EnrollMode.BLOCKED, EnrollMode.fromNote("RECOVERY:", "u2"));
        assertNull(EnrollMode.fromNote(null, "u1"));
    }

    @Test
    void activationLinkSetsModeOnceAndKeepsOtherActions() {
        h.link("VERIFY_EMAIL", UP, ID);
        action.evaluateTriggers(h.ctx);
        assertEquals(EnrollMode.ACTIVATION.note(Fixtures.ACCOUNT), h.notes.get(RsWaEnrollAction.NOTE_MODE));
        assertEquals(Set.of("VERIFY_EMAIL", UP, ID), h.sessionActions);
        // Evaluasi berikutnya (sesudah UPDATE_PASSWORD selesai) tidak mengubah mode.
        h.sessionActions.remove(UP);
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        action.evaluateTriggers(h.ctx);
        assertEquals(EnrollMode.ACTIVATION.note(Fixtures.ACCOUNT), h.notes.get(RsWaEnrollAction.NOTE_MODE));
    }

    /** Syarat A32-T6 butir 4-5: sesi bukan tautan (cookie SSO, atur ulang) untuk akun tanpa nomor atau sedang pemulihan. */
    @Test
    void nonLinkSessionWithoutVerifiedPhoneIsBlockedAndOtherActionsDropped() {
        h.notes.put(org.keycloak.models.DefaultActionTokenKey.ACTION_TOKEN_USER_ID, Fixtures.ACCOUNT);
        h.sessionActions.add(UP); // atur ulang password menambah UPDATE_PASSWORD ke sesi
        action.evaluateTriggers(h.ctx);
        assertEquals(EnrollMode.BLOCKED.note(Fixtures.ACCOUNT), h.notes.get(RsWaEnrollAction.NOTE_MODE));
        assertEquals(Set.of(ID), h.sessionActions, "UPDATE_PASSWORD dibuang, rs-wa-enroll ditambahkan");
        // Walau rs-wa-enroll kini ada di sesi bersama ACTION_TOKEN_USER, mode tetap BLOCKED (ditetapkan sekali).
        action.evaluateTriggers(h.ctx);
        assertEquals(EnrollMode.BLOCKED.note(Fixtures.ACCOUNT), h.notes.get(RsWaEnrollAction.NOTE_MODE));
    }

    /**
     * KEPUTUSAN-802 (F1 review keamanan b791857): catatan kc_action=rs-wa-enroll dibuang di setiap evaluasi, juga sesudah
     * mode ditetapkan, sehingga Keycloak tidak menjalankan aksi sebagai AIA yang dilewati lalu menerbitkan kode.
     */
    @Test
    void kcActionNoteIsDroppedOnEveryEvaluationAndBlockedPageShows() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "niat-1");
        h.clientNotes.put(org.keycloak.models.Constants.KC_ACTION, ID);
        h.clientNotes.put(org.keycloak.models.Constants.KC_ACTION_PARAMETER, "x");
        h.clientNotes.put(org.keycloak.models.Constants.KC_ACTION_EXECUTING, ID);
        action.evaluateTriggers(h.ctx);
        assertEquals(Map.of(org.keycloak.models.Constants.KC_ACTION_STATUS, "error"), h.clientNotes);
        assertEquals(EnrollMode.BLOCKED.note(Fixtures.ACCOUNT), h.notes.get(RsWaEnrollAction.NOTE_MODE));
        assertEquals(Set.of(ID), h.sessionActions);
        // Mode sudah ditetapkan: catatan kc_action baru tetap dibuang (bukan sekali per sesi).
        h.clientNotes.put(org.keycloak.models.Constants.KC_ACTION, ID);
        action.evaluateTriggers(h.ctx);
        assertNull(h.clientNotes.get(org.keycloak.models.Constants.KC_ACTION));
        action.requiredActionChallenge(h.ctx);
        assertBlocked();
    }

    @Test
    void kcActionNoteDroppedForCompleteAccountAndOtherActionsUntouched() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.clientNotes.put(org.keycloak.models.Constants.KC_ACTION, ID);
        action.evaluateTriggers(h.ctx);
        assertEquals(Map.of(org.keycloak.models.Constants.KC_ACTION_STATUS, "error"), h.clientNotes);
        assertNull(h.notes.get(RsWaEnrollAction.NOTE_MODE));
        assertTrue(h.sessionActions.isEmpty());
        // kc_action lain bukan urusan rs-wa-enroll: tidak disentuh.
        h.clientNotes.clear();
        h.clientNotes.put(org.keycloak.models.Constants.KC_ACTION, "CONFIGURE_TOTP");
        action.evaluateTriggers(h.ctx);
        assertEquals(Map.of(org.keycloak.models.Constants.KC_ACTION, "CONFIGURE_TOTP"), h.clientNotes);
    }

    @Test
    void ssoSessionDuringRecoveryIsBlocked() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "niat-1");
        action.evaluateTriggers(h.ctx);
        assertTrue(h.sessionActions.contains(ID));
        action.requiredActionChallenge(h.ctx);
        assertBlocked();
    }

    @Test
    void enrolledNormalLoginIsUntouched() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        action.evaluateTriggers(h.ctx);
        assertNull(h.notes.get(RsWaEnrollAction.NOTE_MODE));
        assertTrue(h.sessionActions.isEmpty());
        // Aksi tingkat pengguna yang tertinggal untuk akun lengkap: selesai tanpa perubahan apa pun.
        action.requiredActionChallenge(h.ctx);
        assertEquals(1, h.count(h.ctxRec, "success"));
        assertTrue(relay.requests.isEmpty());
        assertEquals(Map.of(WaUser.ATTR_PHONE, Fixtures.PHONE), h.attrs);
    }

    /** KEPUTUSAN-759 (a), (b): aksi enroll sebelum UPDATE_PASSWORD selesai ditolak di server, bukan karena urutan alur. */
    @Test
    void activationBeforePasswordUpdateIsBlocked() {
        h.link(UP, ID);
        action.evaluateTriggers(h.ctx);
        action.requiredActionChallenge(h.ctx);
        assertBlocked();
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertTrue(relay.requests.isEmpty(), "relay tidak dipanggil");
        assertNull(h.attrs.get(WaUser.ATTR_PHONE_PENDING));
    }

    @Test
    void unverifiedEmailOrDisabledAccountIsBlocked() {
        activationReady();
        h.emailVerified = false;
        action.requiredActionChallenge(h.ctx);
        assertBlocked();
        h.emailVerified = true;
        h.enabled = false;
        action.requiredActionChallenge(h.ctx);
        assertEquals(2, h.count(h.ctxRec, "challenge"));
        assertFalse(h.ctxRec.called("success"));
    }

    // ------------------------------------------------------------------------------------------- aktivasi

    @Test
    void prefilledNumberShowsOnlyLastFourDigitsAndSendsEnrollToPending() {
        activationReady();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        action.requiredActionChallenge(h.ctx);
        assertEquals("confirm", h.step());
        assertEquals("7890", h.lastAttribute(RsWaEnrollAction.ATTR_HINT)[1]);
        assertTrue(relay.requests.isEmpty(), "membuka halaman tidak mengirim kode");
        h.post(RsWaEnrollAction.PARAM_SEND, "1");
        action.processAction(h.ctx);
        assertEquals(1, relay.requests.size());
        assertSame(Purpose.ENROLL, relay.requests.get(0).purpose());
        assertEquals(Fixtures.PHONE, relay.requests.get(0).recipient());
        assertEquals("code", h.step());
        assertNoFullPhoneInForm();
    }

    @Test
    void fullActivationBindsVerifiedPhoneNotifiesAndOffersRecoveryCodes() {
        activationReady();
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "0812-3456-7890");
        action.processAction(h.ctx);
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE_PENDING), "nomor diketik disimpan sesudah relay menerima");
        assertNull(h.attrs.get(WaUser.ATTR_PHONE), "belum faktor sebelum kode benar");
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE.toLowerCase(java.util.Locale.ROOT));
        action.processAction(h.ctx);
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE));
        assertNull(h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        assertNull(h.attrs.get(WaUser.ATTR_RECOVERY_BOUND_AT), "aktivasi bukan pemulihan");
        assertEquals(List.of("7890|aktivasi"), h.notifier.calls, "email pemberitahuan dengan 4 digit terakhir");
        assertEquals(List.of("activation"), h.events.bound);
        assertEquals("offer", h.step());
        assertFalse(h.ctxRec.called("success"), "tawaran kode pemulihan sebelum selesai");
        assertNull(h.notes.get(OtpEngine.NOTE_CHALLENGE), "kode sekali pakai");
        // Kode yang sama dikirim ulang (replay) tidak mengikat ulang dan tidak memanggil apa pun.
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertEquals(1, h.notifier.calls.size());
        assertEquals("offer", h.step());
        // Lewati: tidak ada kredensial atau aksi tambahan.
        h.post(RsWaEnrollAction.PARAM_RECOVERY_CODES, RsWaEnrollAction.RECOVERY_CODES_SKIP);
        action.processAction(h.ctx);
        assertEquals(1, h.count(h.ctxRec, "success"));
        assertFalse(h.sessionActions.contains(RsWaEnrollAction.RECOVERY_CODES_ACTION));
        assertNoFullPhoneInForm();
    }

    @Test
    void offerCreateAddsBuiltInRecoveryCodesAction() {
        bindViaActivation();
        h.post(RsWaEnrollAction.PARAM_RECOVERY_CODES, RsWaEnrollAction.RECOVERY_CODES_CREATE);
        action.processAction(h.ctx);
        assertTrue(h.sessionActions.contains(RsWaEnrollAction.RECOVERY_CODES_ACTION));
        assertEquals(1, h.count(h.ctxRec, "success"));
    }

    @Test
    void noOfferWhenRecoveryCodesDisabledInRealm() {
        h.recoveryCodesEnabled = false;
        bindViaActivation();
        assertEquals(1, h.count(h.ctxRec, "success"));
    }

    // ------------------------------------------------------- CR-048 B48-T2/B48-T3: realm pasien, mode kode pemulihan

    // trace: B48-T3 (KEPUTUSAN-1342): aktivasi pasien mengikat nomor yang diketik (Q48-1, KEPUTUSAN-662 jalur
    // cadangan sampai isian formulir B48-T5) lewat relay realm pasien; kode pemulihan opsional (Q48-2 B, KEPUTUSAN-664)
    @Test
    void pasienActivationBindsTypedNumberWithPasienRealmAndOptionalRecoveryCodes() {
        h.realmName = "pasien";
        h.realmAttrs.put(WaRealm.ATTR_RECOVERY_CODES, "optional");
        activationReady();
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertEquals("pasien", relay.requests.get(0).realm());
        assertSame(Purpose.ENROLL, relay.requests.get(0).purpose());
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals("offer", h.step());
        assertEquals(false, h.lastAttribute(RsWaEnrollAction.ATTR_RECOVERY_REQUIRED)[1]);
        h.post(RsWaEnrollAction.PARAM_RECOVERY_CODES, RsWaEnrollAction.RECOVERY_CODES_SKIP);
        action.processAction(h.ctx);
        assertEquals(1, h.count(h.ctxRec, "success"));
        assertFalse(h.sessionActions.contains(RsWaEnrollAction.RECOVERY_CODES_ACTION));
    }

    // trace: B48-T2 negatif: realm yang belum beralih (admin, TD-450) tidak pernah mengirim kode atau mengikat nomor
    @Test
    void unservedRealmNeverSendsOrBinds() {
        h.realmName = "admin";
        activationReady();
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertTrue(relay.requests.isEmpty());
        assertNull(h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertFalse(h.ctxRec.called("success"));
    }

    // trace: B48-T2 (Q48-2 B, KEPUTUSAN-1341): mode wajib (staf) menolak "lewati"; hanya "buat" yang menyelesaikan aksi
    @Test
    void requiredRecoveryCodesRefuseSkip() {
        h.realmAttrs.put(WaRealm.ATTR_RECOVERY_CODES, "required");
        bindViaActivation();
        assertEquals("offer", h.step());
        assertEquals(true, h.lastAttribute(RsWaEnrollAction.ATTR_RECOVERY_REQUIRED)[1]);
        h.post(RsWaEnrollAction.PARAM_RECOVERY_CODES, RsWaEnrollAction.RECOVERY_CODES_SKIP);
        action.processAction(h.ctx);
        assertFalse(h.ctxRec.called("success"), "lewati ditolak pada mode wajib");
        assertEquals("offer", h.step());
        h.post(RsWaEnrollAction.PARAM_RECOVERY_CODES, "lain");
        action.processAction(h.ctx);
        assertFalse(h.ctxRec.called("success"));
        h.post(RsWaEnrollAction.PARAM_RECOVERY_CODES, RsWaEnrollAction.RECOVERY_CODES_CREATE);
        action.processAction(h.ctx);
        assertTrue(h.sessionActions.contains(RsWaEnrollAction.RECOVERY_CODES_ACTION));
        assertEquals(1, h.count(h.ctxRec, "success"));
    }

    @Test
    void offRecoveryCodesSkipOfferEvenWhenActionEnabled() {
        h.realmAttrs.put(WaRealm.ATTR_RECOVERY_CODES, "off");
        bindViaActivation();
        assertEquals(1, h.count(h.ctxRec, "success"));
        assertFalse(h.sessionActions.contains(RsWaEnrollAction.RECOVERY_CODES_ACTION));
    }

    @ParameterizedTest(name = "{0}/{1} -> {2}")
    @CsvSource({
        // nilai atribut (kosong = tidak ada), aksi aktif, mode
        "'',true,OPTIONAL",
        "'',false,OFF",
        "optional,true,OPTIONAL",
        "OPTIONAL,true,OPTIONAL",
        "optional,false,OFF",
        "off,true,OFF",
        "required,true,REQUIRED",
        "required,false,REQUIRED",
        "wajib,true,REQUIRED",
        "' ',true,REQUIRED",
    })
    void recoveryCodesModeTable(String value, boolean enabled, String expected) {
        assertSame(WaRealm.RecoveryCodes.valueOf(expected), WaRealm.RecoveryCodes.parse(value.isEmpty() ? null : value, enabled));
    }

    @Test
    void invalidTypedNumberIsRejectedPerFieldWithoutRelayOrEcho() {
        activationReady();
        for (String bad : List.of("+6581234567", "0081234567890", "08123abc4567", "08123456789012345678901", "")) {
            h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, bad);
            action.processAction(h.ctx);
            assertEquals("input", h.step(), bad);
        }
        assertTrue(relay.requests.isEmpty());
        assertNull(h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        FormMessage m = (FormMessage) h.formRec.last("addError")[0];
        assertEquals(RsWaEnrollAction.PARAM_PHONE, m.getField());
        assertEquals(RsWaEnrollAction.MSG_PHONE_INVALID, m.getMessage());
    }

    @Test
    void wrongCodeCountsBruteForceOtpAndDoesNotBind() {
        sentToPending();
        h.post(RsWaEnrollAction.PARAM_CODE, WRONG);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals(Set.of("otp"), h.protectorRec.last("failedLogin")[4], "dihitung per akun, kategori otp");
        assertEquals(List.of("invalid_user_credentials|code_wrong"), h.events.errors);
        assertEquals(RsWaOtpFormAuthenticator.MSG_CODE_INVALID, ((FormMessage) h.formRec.last("addError")[0]).getMessage());
        assertEquals("code", h.step(), "percobaan tersisa");
        assertTrue(h.notifier.calls.isEmpty());
    }

    @Test
    void fifthWrongCodeCancelsChallenge() {
        sentToPending();
        for (int i = 0; i < OtpPolicy.MAX_FAILURES_PER_CODE; i++) {
            h.post(RsWaEnrollAction.PARAM_CODE, WRONG);
            action.processAction(h.ctx);
        }
        assertEquals(5, h.count(h.protectorRec, "failedLogin"));
        assertNull(h.notes.get(OtpEngine.NOTE_CHALLENGE));
        assertEquals("confirm", h.step(), "minta kode baru");
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE), "kode benar sesudah tantangan batal tidak diterima");
        assertEquals(6, h.count(h.protectorRec, "failedLogin"));
    }

    @Test
    void expiredCodeIsRejected() {
        sentToPending();
        Time.setOffset(301);
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals(List.of("invalid_user_credentials|code_expired"), h.events.errors);
    }

    @Test
    void codeWithoutChallengeIsRejectedAndCounted() {
        activationReady();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals(1, h.count(h.protectorRec, "failedLogin"));
    }

    /** Kode untuk nomor A tidak berlaku sesudah nomor pending diganti B di tab lain (MAC mengikat nomor). */
    @Test
    void codeIsBoundToTheNumberItWasSentTo() {
        sentToPending();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.OTHER_PHONE);
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
    }

    @Test
    void lockedAccountNeitherSendsNorVerifies() {
        sentToPending();
        h.locked = true;
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE), "kode benar pun ditolak saat terkunci");
        assertNull(h.notes.get(OtpEngine.NOTE_CHALLENGE));
        assertEquals(RsWaEnrollAction.MSG_LOCKED, h.formRec.last("setError")[0]);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081298765432");
        action.processAction(h.ctx);
        assertEquals(1, relay.requests.size(), "tidak ada kirim saat terkunci");
    }

    /** Relay mati atau batas laju: tidak ada jalan pintas; nomor diketik tidak disimpan. */
    @Test
    void relayFailureOrRateLimitFailsClosed() {
        activationReady();
        for (java.util.function.Function<RelayClient.Request, RelayClient.Response> answer : List.<java.util.function.Function<
                RelayClient.Request, RelayClient.Response>>of(r -> new RelayClient.Failed("transport"),
                r -> new RelayClient.RateLimited(), r -> new RelayClient.Rejected())) {
            relay.answer = answer;
            h.notes.remove(OtpEngine.NOTE_LAST_SENT);
            h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
            action.processAction(h.ctx);
            assertEquals(RsWaOtpFormAuthenticator.MSG_NOT_SENT, h.formRec.last("setError")[0]);
            assertNull(h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        }
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals(List.of("rs_wa_otp_not_sent|not_sent_relay_failed", "rs_wa_otp_not_sent|not_sent_relay_rate_limited",
                "rs_wa_otp_not_sent|not_sent_relay_rejected", "invalid_user_credentials|code_no_challenge"), h.events.errors);
    }

    /** Penjaga lapis 2 (ADR-032 butir 4) juga berlaku untuk enroll: kode tetap ditolak di production. */
    @Test
    void staticSenderRefusedInProduction() {
        action = h.action(new OtpEngine(Fixtures.parsed(null), relay, new SecureRandom()));
        activationReady();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        h.post(RsWaEnrollAction.PARAM_SEND, "1");
        action.processAction(h.ctx);
        assertEquals(List.of("rs_wa_otp_not_sent|not_sent_static_in_production"), h.events.errors);
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
    }

    @Test
    void resendWithinCooldownSkipsRelay() {
        sentToPending();
        h.post(RsWaEnrollAction.PARAM_RESEND, "1");
        action.processAction(h.ctx);
        assertEquals(1, relay.requests.size());
        assertEquals(RsWaOtpFormAuthenticator.MSG_WAIT, h.formRec.last("setInfo")[0]);
    }

    /** KEPUTUSAN-783/800: tanpa email pemberitahuan nomor tidak diikat. */
    @Test
    void notificationFailureDoesNotBind() {
        h.notifier.ok = false;
        sentToPending();
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        assertTrue(h.events.bound.isEmpty());
        assertEquals(RsWaEnrollAction.MSG_BIND_FAILED, h.formRec.last("setError")[0]);
        assertEquals(List.of("email_send_failed|notify_failed"), h.events.errors);
    }

    // ------------------------------------------------- masa tenggang token aksi (O5, KEPUTUSAN-848, SRC-1638 c-i)

    @Test
    void codeEnteredAfterTheLinkExpiredDoesNotBind() {
        sentToPending();
        long now = (Time.currentTimeMillis() / 1000);
        h.tokenKey(Fixtures.ACCOUNT, now - 1); // tautan dibuka sebelum kedaluwarsa, kode dimasukkan sesudahnya
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE), "nomor tidak diikat sesudah token aksi kedaluwarsa");
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE_PENDING));
        assertTrue(h.notifier.calls.isEmpty(), "tanpa email pemberitahuan");
        assertTrue(h.events.bound.isEmpty());
        assertNull(h.notes.get(OtpEngine.NOTE_CHALLENGE), "tantangan dibuang");
        assertEquals(RsWaEnrollAction.MSG_LINK_EXPIRED, h.formRec.last("setError")[0]);
        assertTrue(h.formRec.called("createErrorPage"));
        assertFalse(h.ctxRec.called("success"));
        assertEquals(List.of("expired_code|link_expired"), h.events.errors);
    }

    @Test
    void recoveryAfterTheLinkExpiredDoesNotBindAndKeepsResetPending() {
        recoveryReady();
        h.post(RsWaEnrollAction.PARAM_PASSWORD, EnrollHarness.PASSWORD);
        action.processAction(h.ctx);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "0812-3456-7890");
        action.processAction(h.ctx);
        h.tokenKey(Fixtures.ACCOUNT, (Time.currentTimeMillis() / 1000) - 1);
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE));
        assertEquals("niat-1", h.attrs.get(WaUser.ATTR_RESET_PENDING));
        assertNull(h.attrs.get(WaUser.ATTR_RECOVERY_BOUND_AT));
        assertEquals(RsWaEnrollAction.MSG_LINK_EXPIRED, h.formRec.last("setError")[0]);
    }

    @Test
    void sendAfterTheLinkExpiredDoesNotCallTheRelay() {
        activationReady();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        h.tokenKey(Fixtures.ACCOUNT, (Time.currentTimeMillis() / 1000) - 1);
        h.post(RsWaEnrollAction.PARAM_SEND, "1");
        action.processAction(h.ctx);
        assertTrue(relay.requests.isEmpty());
        assertEquals(RsWaEnrollAction.MSG_LINK_EXPIRED, h.formRec.last("setError")[0]);
    }

    @Test
    void linkExpiryFollowsKeycloakAndFailsClosed() {
        long now = (Time.currentTimeMillis() / 1000);
        h.tokenKey(Fixtures.ACCOUNT, now);
        assertFalse(RsWaEnrollAction.linkExpired(h.session, h.user, now), "tepat exp masih berlaku (Keycloak: now > exp)");
        assertTrue(RsWaEnrollAction.linkExpired(h.session, h.user, now + 1));
        h.tokenKey("pengguna-lain", now + 3600);
        assertTrue(RsWaEnrollAction.linkExpired(h.session, h.user, now), "kunci milik pengguna lain");
        h.notes.put(RsWaEnrollAction.NOTE_ACTION_TOKEN_KEY, "rusak");
        assertTrue(RsWaEnrollAction.linkExpired(h.session, h.user, now), "kunci rusak");
        h.notes.put(RsWaEnrollAction.NOTE_ACTION_TOKEN_KEY, "YQ.bukan-angka.x.y");
        assertTrue(RsWaEnrollAction.linkExpired(h.session, h.user, now), "exp bukan angka");
        h.notes.remove(RsWaEnrollAction.NOTE_ACTION_TOKEN_KEY);
        assertTrue(RsWaEnrollAction.linkExpired(h.session, h.user, now), "tanpa kunci");
    }

    // ------------------------------------------------------------------------------------------ pemulihan

    @Test
    void recoveryRequiresCurrentPasswordBeforeAnything() {
        recoveryReady();
        action.requiredActionChallenge(h.ctx);
        assertEquals("password", h.step());
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "081234567890");
        action.processAction(h.ctx);
        assertTrue(relay.requests.isEmpty(), "kirim kode tanpa password saat ini ditolak");
        assertEquals("password", h.step());
        h.post(RsWaEnrollAction.PARAM_PASSWORD, "Salah-" + "x".repeat(8));
        action.processAction(h.ctx);
        assertEquals(Set.of("password"), h.protectorRec.last("failedLogin")[4]);
        assertEquals(RsWaEnrollAction.MSG_PASSWORD_INVALID, ((FormMessage) h.formRec.last("addError")[0]).getMessage());
        assertEquals("password", h.step());
        assertNull(h.notes.get(RsWaEnrollAction.NOTE_PASSWORD));
    }

    @Test
    void recoveryBindsNewNumberClearsPendingResetAndRecordsTime() {
        recoveryReady();
        h.post(RsWaEnrollAction.PARAM_PASSWORD, EnrollHarness.PASSWORD);
        action.processAction(h.ctx);
        assertEquals("input", h.step());
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "+62 812 9876 5432");
        action.processAction(h.ctx);
        assertEquals(Fixtures.OTHER_PHONE, relay.requests.get(0).recipient());
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        long before = Time.currentTimeMillis();
        action.processAction(h.ctx);
        assertEquals(Fixtures.OTHER_PHONE, h.attrs.get(WaUser.ATTR_PHONE));
        assertNull(h.attrs.get(WaUser.ATTR_RESET_PENDING));
        Instant at = Instant.parse(h.attrs.get(WaUser.ATTR_RECOVERY_BOUND_AT));
        assertTrue(!at.isBefore(Instant.ofEpochMilli(before - 1000)), at.toString());
        assertEquals(List.of("5432|pemulihan"), h.notifier.calls);
        assertEquals(List.of("recovery"), h.events.bound);
        assertEquals("offer", h.step());
    }

    @Test
    void lockedAccountCannotTryPasswordInRecovery() {
        recoveryReady();
        h.locked = true;
        h.post(RsWaEnrollAction.PARAM_PASSWORD, EnrollHarness.PASSWORD);
        action.processAction(h.ctx);
        assertNull(h.notes.get(RsWaEnrollAction.NOTE_PASSWORD));
        assertEquals(RsWaEnrollAction.MSG_LOCKED, h.formRec.last("setError")[0]);
    }

    // ------------------------------------------------------------------- R1 A32-T6 (KEPUTUSAN-841): jalur token aksi

    private static final String RC = RsWaEnrollAction.RECOVERY_CODES_ACTION;

    @ParameterizedTest(name = "mode {0}: aksi pengguna dibuang = {1}")
    @CsvSource({"RECOVERY,true", "BLOCKED,true", "ACTIVATION,false"})
    void userLevelPasswordAndRecoveryCodeActionsDroppedOnlyInRecoveryAndBlocked(String mode, boolean dropped) {
        h.userActions.addAll(List.of(UP, RC, "VERIFY_EMAIL"));
        switch (mode) {
            case "RECOVERY" -> {
                h.attrs.put(WaUser.ATTR_RESET_PENDING, "niat-1");
                h.link(ID);
            }
            case "ACTIVATION" -> h.link(UP, ID);
            default -> h.link(UP); // atur ulang password akun tanpa nomor
        }
        action.evaluateTriggers(h.ctx);
        assertEquals(EnrollMode.valueOf(mode).note(Fixtures.ACCOUNT), h.notes.get(RsWaEnrollAction.NOTE_MODE));
        assertEquals(dropped ? Set.of("VERIFY_EMAIL") : Set.of(UP, RC, "VERIFY_EMAIL"), h.userActions);
        assertEquals(dropped ? List.of("not_allowed|user_actions_dropped") : List.of(), h.events.errors);
    }

    @Test
    void userActionsAddedLaterAreDroppedOnEveryEvaluationAndEventOnlyWhenSomethingDropped() {
        recoveryReady();
        assertEquals(List.of(), h.events.errors, "tanpa aksi pengguna tidak ada event");
        h.userActions.add(UP); // dipasang admin di tengah sesi
        action.evaluateTriggers(h.ctx);
        assertEquals(Set.of(), h.userActions);
        action.evaluateTriggers(h.ctx);
        assertEquals(List.of("not_allowed|user_actions_dropped"), h.events.errors);
    }

    @Test
    void recoveryStoresPasswordStampWithoutSecret() {
        recoveryReady();
        String stamp = h.notes.get(RsWaEnrollAction.NOTE_PASSWORD_STAMP);
        assertEquals("kredensial-password-1@1700000000000", stamp);
        assertFalse(stamp.contains(EnrollHarness.PASSWORD));
    }

    @Test
    void passwordChangedBeforePasswordStepBlocksWithoutCheckingPassword() {
        recoveryReady();
        h.passwordCredential = EnrollHarness.credential("kredensial-password-2", 1_700_000_100_000L);
        h.post(RsWaEnrollAction.PARAM_PASSWORD, EnrollHarness.PASSWORD);
        action.processAction(h.ctx);
        assertNull(h.notes.get(RsWaEnrollAction.NOTE_PASSWORD));
        assertEquals(EnrollMode.BLOCKED.note(Fixtures.ACCOUNT), h.notes.get(RsWaEnrollAction.NOTE_MODE));
        assertEquals(List.of("not_allowed|password_changed_in_session"), h.events.errors);
        assertEquals(RsWaEnrollAction.MSG_BLOCKED, h.formRec.last("setError")[0]);
        assertEquals("niat-1", h.attrs.get(WaUser.ATTR_RESET_PENDING));
        // Sesi tetap BLOCKED pada permintaan berikutnya.
        h.post(RsWaEnrollAction.PARAM_PASSWORD, EnrollHarness.PASSWORD);
        action.processAction(h.ctx);
        assertNull(h.notes.get(RsWaEnrollAction.NOTE_PASSWORD));
    }

    @Test
    void passwordChangedAfterPasswordStepBlocksBindingAndKeepsResetPending() {
        recoveryReady();
        h.post(RsWaEnrollAction.PARAM_PASSWORD, EnrollHarness.PASSWORD);
        action.processAction(h.ctx);
        h.post(RsWaEnrollAction.PARAM_SEND, "1", RsWaEnrollAction.PARAM_PHONE, "+62 812 9876 5432");
        action.processAction(h.ctx);
        h.passwordCredential = EnrollHarness.credential("kredensial-password-1", 1_700_000_100_000L); // createdDate berubah
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertNull(h.attrs.get(WaUser.ATTR_PHONE), "nomor tidak terikat");
        assertEquals("niat-1", h.attrs.get(WaUser.ATTR_RESET_PENDING));
        assertNull(h.attrs.get(WaUser.ATTR_RECOVERY_BOUND_AT));
        assertEquals(List.of(), h.notifier.calls);
        assertEquals(List.of(), h.events.bound);
        assertEquals(List.of("not_allowed|password_changed_in_session"), h.events.errors);
    }

    @Test
    void recoveryWithoutPasswordCredentialIsBlockedAtPasswordStep() {
        h.passwordCredential = null;
        recoveryReady();
        assertNull(h.notes.get(RsWaEnrollAction.NOTE_PASSWORD_STAMP));
        h.post(RsWaEnrollAction.PARAM_PASSWORD, EnrollHarness.PASSWORD);
        action.processAction(h.ctx);
        assertNull(h.notes.get(RsWaEnrollAction.NOTE_PASSWORD));
        assertEquals(List.of("not_allowed|password_changed_in_session"), h.events.errors);
    }

    // -------------------------------------------------------------------------------- rs-wa-otp-form, factory

    @Test
    void otpFormNeverUsesEnrollPurpose() {
        KcHarness k = new KcHarness();
        k.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        AuthenticatorConfigModel c = new AuthenticatorConfigModel();
        c.setConfig(Map.of(RsWaOtpFormAuthenticator.CONFIG_PURPOSE, "enroll"));
        k.config = c;
        OtpEngine.Subject s = RsWaOtpFormAuthenticator.subject(k.ctx, k.userModel);
        assertNull(s.purpose());
        assertFalse(s.valid());
    }

    @Test
    void factoryIsOneTimeAndFailsClosedWithoutOtpFactory() {
        RsWaEnrollActionFactory f = new RsWaEnrollActionFactory();
        assertTrue(f.isOneTimeAction());
        assertEquals("rs-wa-enroll", f.getId());
        assertTrue(f.getConfigMetadata().isEmpty());
        OtpEngine e = RsWaEnrollActionFactory.engine(null);
        OtpEngine.SendResult r = e.send(new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.ENROLL),
                new Fixtures.MapNotes(), Fixtures.SESSION, Fixtures.TAB, Fixtures.T0);
        assertInstanceOf(OtpEngine.NotSent.class, r);
        assertSame(OtpEngine.Unavailable.CONFIG_INVALID, ((OtpEngine.NotSent) r).reason());
    }

    @Test
    void initiatedActionIsNotSupported() {
        assertSame(org.keycloak.authentication.InitiatedActionSupport.NOT_SUPPORTED, action.initiatedActionSupport());
    }

    @Test
    void eventsAndPageNeverCarryPhoneOrCode() {
        sentToPending();
        h.post(RsWaEnrollAction.PARAM_CODE, WRONG);
        action.processAction(h.ctx);
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        String all = String.join(" ", h.events.errors) + String.join(" ", h.events.bound) + String.join(" ", h.notifier.calls);
        for (String secret : new String[] {Fixtures.PHONE, "81234567890", Fixtures.CODE}) {
            assertFalse(all.contains(secret), all);
        }
        assertNoFullPhoneInForm();
        assertNotNull(h.attrs.get(WaUser.ATTR_PHONE));
    }

    // ------------------------------------------------------------------------------------------- bantu

    private void activationReady() {
        h.link("VERIFY_EMAIL", UP, ID);
        action.evaluateTriggers(h.ctx);
        h.sessionActions.remove("VERIFY_EMAIL");
        h.sessionActions.remove(UP); // Keycloak membuang UPDATE_PASSWORD dari aksi sesi saat selesai
    }

    private void recoveryReady() {
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "niat-1");
        h.link(ID);
        action.evaluateTriggers(h.ctx);
        assertEquals(EnrollMode.RECOVERY.note(Fixtures.ACCOUNT), h.notes.get(RsWaEnrollAction.NOTE_MODE));
    }

    private void sentToPending() {
        activationReady();
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        h.post(RsWaEnrollAction.PARAM_SEND, "1");
        action.processAction(h.ctx);
        assertEquals(1, relay.requests.size());
    }

    private void bindViaActivation() {
        sentToPending();
        h.post(RsWaEnrollAction.PARAM_CODE, Fixtures.CODE);
        action.processAction(h.ctx);
        assertEquals(Fixtures.PHONE, h.attrs.get(WaUser.ATTR_PHONE));
    }

    private void assertBlocked() {
        assertFalse(h.ctxRec.called("success"));
        assertEquals(RsWaEnrollAction.MSG_BLOCKED, h.formRec.last("setError")[0]);
        assertTrue(h.formRec.called("createErrorPage"));
        assertTrue(h.events.errors.contains("not_allowed|blocked"), h.events.errors.toString());
    }

    private void assertNoFullPhoneInForm() {
        for (Object[] a : h.formRec.args) {
            String s = Arrays.deepToString(a);
            assertFalse(s.contains("81234567890") || s.contains("81298765432"), "formulir memuat nomor lengkap: " + s);
        }
    }
}
