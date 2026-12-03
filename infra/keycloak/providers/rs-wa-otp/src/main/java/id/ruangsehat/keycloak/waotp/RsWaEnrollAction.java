package id.ruangsehat.keycloak.waotp;

import jakarta.ws.rs.core.MultivaluedMap;
import jakarta.ws.rs.core.Response;
import java.time.Instant;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;
import org.keycloak.authentication.RequiredActionContext;
import org.keycloak.authentication.RequiredActionProvider;
import org.keycloak.common.util.Time;
import org.keycloak.events.Errors;
import org.keycloak.forms.login.LoginFormsProvider;
import org.keycloak.models.Constants;
import org.keycloak.models.DefaultActionTokenKey;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.RequiredActionProviderModel;
import org.keycloak.models.UserCredentialModel;
import org.keycloak.models.UserModel;
import org.keycloak.models.credential.PasswordCredentialModel;
import org.keycloak.models.utils.FormMessage;
import org.keycloak.services.managers.BruteForceProtector;
import org.keycloak.sessions.AuthenticationSessionModel;

/**
 * Required action {@code rs-wa-enroll}: mendaftarkan nomor WhatsApp HR (ADR-032 butir 6, 7.1, dan 7.3; A32-T5).
 *
 * <p>Hanya berjalan di sesi yang dibuka tautan email ({@link EnrollMode}; KEPUTUSAN-759, KEPUTUSAN-799):
 *
 * <ul>
 *   <li>aktivasi: sesudah {@code UPDATE_PASSWORD} dari tautan yang sama selesai (penanda: mode {@code ACTIVATION}
 *       ditetapkan saat token ditangani, dan {@code UPDATE_PASSWORD} sudah keluar dari aksi sesi; KEPUTUSAN-759 a);
 *   <li>pemulihan: password saat ini dimasukkan dulu (dihitung brute force kategori {@code password}), lalu nomor baru.
 * </ul>
 *
 * Nomor diketik HR atau diambil dari {@code rs_wa_phone_pending}, kode dikirim lewat {@code otp-relay} dengan {@code
 * purpose=enroll} (mesin {@link OtpEngine} yang sama dengan rs-wa-otp-form), dan hanya kode benar yang menulis {@code
 * rs_wa_phone}. Kode salah dihitung brute force realm kategori {@code otp} per akun lintas sesi (KEPUTUSAN-758 butir 2).
 * Sesudah terikat: email pemberitahuan dengan empat digit terakhir (KEPUTUSAN-783; gagal kirim = tidak diikat), event
 * {@code UPDATE_CREDENTIAL} (E-04), lalu tawaran kode pemulihan opsional (P32-3 B).
 *
 * <p>Sesi tautan diakhiri Keycloak dengan halaman info tanpa sesi pengguna ({@code END_AFTER_REQUIRED_ACTIONS} token
 * aksi), sehingga login pertama selalu lewat rs-wa-gate dan rs-wa-otp-form (syarat A32-T6 butir 4). Di sesi lain
 * (cookie SSO, autentikasi ulang, atur ulang password) akun tanpa nomor terverifikasi atau yang sedang pemulihan
 * berhenti di halaman galat tanpa kelanjutan, sehingga tidak ada kode otorisasi (syarat A32-T6 butir 4 dan 5), juga
 * bila permintaan otorisasi membawa {@code kc_action=rs-wa-enroll} ({@link #dropKcAction}, KEPUTUSAN-802).
 *
 * <p>Halaman tidak pernah memuat nomor lengkap, hanya empat digit terakhir (KEPUTUSAN-772); nomor yang diketik tidak
 * dipantulkan kembali. Log dan event hanya memuat kelas alasan.
 */
final class RsWaEnrollAction implements RequiredActionProvider {
    static final String TEMPLATE = "login-rs-wa-enroll.ftl";
    static final String NOTE_MODE = "rs-wa-enroll.mode";
    /** ID pengguna sesudah password saat ini benar (mode pemulihan). */
    static final String NOTE_PASSWORD = "rs-wa-enroll.password";
    /** ID pengguna sesudah nomor terikat di sesi ini (langkah tawaran kode pemulihan). */
    static final String NOTE_BOUND = "rs-wa-enroll.bound";
    static final String RECOVERY_CODES_ACTION = UserModel.RequiredAction.CONFIGURE_RECOVERY_AUTHN_CODES.name();

    static final String PARAM_PASSWORD = "password";
    static final String PARAM_PHONE = "phone";
    static final String PARAM_SEND = "send";
    static final String PARAM_EDIT = "edit";
    static final String PARAM_RESEND = RsWaOtpFormAuthenticator.PARAM_RESEND;
    static final String PARAM_CODE = RsWaOtpFormAuthenticator.PARAM_CODE;
    static final String PARAM_RECOVERY_CODES = "recovery-codes";
    static final String RECOVERY_CODES_CREATE = "create";
    static final String RECOVERY_CODES_SKIP = "skip";

    static final String ATTR_STEP = "rsWaStep";
    static final String ATTR_HINT = "rsWaHint";

    static final String MSG_BLOCKED = "rsWaEnrollDitolak";
    static final String MSG_LOCKED = "rsWaEnrollTerkunci";
    static final String MSG_PHONE_INVALID = "rsWaEnrollNomorTidakValid";
    static final String MSG_PASSWORD_INVALID = "rsWaEnrollPasswordSalah";
    static final String MSG_BIND_FAILED = "rsWaEnrollGagalSimpan";

    /** Langkah layar (atribut {@code rsWaStep} templat). */
    enum Step {
        PASSWORD("password"),
        CONFIRM("confirm"),
        INPUT("input"),
        CODE("code"),
        OFFER("offer");

        final String wire;

        Step(String wire) {
            this.wire = wire;
        }
    }

    private final OtpEngine engine;
    private final EnrollNotifier notifier;
    private final EnrollEvents events;

    RsWaEnrollAction(OtpEngine engine, EnrollNotifier notifier, EnrollEvents events) {
        this.engine = engine;
        this.notifier = notifier;
        this.events = events;
    }

    /**
     * Menetapkan mode sekali per sesi autentikasi. Pada mode {@link EnrollMode#BLOCKED} aksi sesi lain dibuang dan
     * rs-wa-enroll ditambahkan, sehingga tidak ada aksi lain (misalnya {@code UPDATE_PASSWORD} dari tautan yang tidak
     * berhak) yang berjalan sebelum penolakan, dan alur tidak dapat selesai.
     */
    @Override
    public void evaluateTriggers(RequiredActionContext ctx) {
        UserModel user = ctx.getUser();
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        dropKcAction(as);
        if (user == null || as == null || as.getAuthNote(NOTE_MODE) != null) {
            return;
        }
        Set<String> actions = new HashSet<>(as.getRequiredActions());
        boolean tokenForUser = user.getId() != null && user.getId().equals(as.getAuthNote(DefaultActionTokenKey.ACTION_TOKEN_USER_ID));
        EnrollMode m = EnrollMode.decide(tokenForUser, actions, user.isEnabled(), WaUser.resetPending(user::getFirstAttribute),
                WaUser.verifiedPhone(user::getFirstAttribute) != null);
        if (m == null) {
            return;
        }
        as.setAuthNote(NOTE_MODE, m.note(user.getId()));
        if (m == EnrollMode.BLOCKED) {
            for (String a : actions) {
                if (!RsWaEnrollActionFactory.ID.equals(a)) {
                    as.removeRequiredAction(a);
                }
            }
            as.addRequiredAction(RsWaEnrollActionFactory.ID);
        }
    }

    /**
     * KEPUTUSAN-802 (perbaikan F1 review keamanan b791857). Dipanggil pada setiap evaluasi pemicu, sebelum pengembalian
     * dini mode. Keycloak 26.8.2 membaca catatan klien {@code kc_action} sesudah {@code evaluateRequiredActionTriggers};
     * bila catatan itu {@code rs-wa-enroll}, aksi dijalankan sebagai AIA, ditolak karena {@code initiatedActionSupport}
     * NOT_SUPPORTED, dimasukkan ke {@code ignoredActions}, lalu alur selesai dengan kode otorisasi walau mode BLOCKED
     * ({@code AuthenticationManager.executeAction}, [SRC-1601]). Catatan dibuang di sini dengan status {@code error}
     * (sama dengan yang dipasang Keycloak untuk AIA yang tidak didukung), sehingga aksi berjalan sebagai aksi wajib biasa
     * dan penjaga mode berlaku. AIA tetap tidak didukung (TD-157).
     */
    static void dropKcAction(AuthenticationSessionModel as) {
        if (as == null || !RsWaEnrollActionFactory.ID.equals(as.getClientNote(Constants.KC_ACTION))) {
            return;
        }
        as.removeClientNote(Constants.KC_ACTION);
        as.removeClientNote(Constants.KC_ACTION_PARAMETER);
        as.removeClientNote(Constants.KC_ACTION_EXECUTING);
        as.setClientNote(Constants.KC_ACTION_STATUS, RequiredActionContext.KcActionStatus.ERROR.name().toLowerCase(Locale.ROOT));
    }

    @Override
    public void requiredActionChallenge(RequiredActionContext ctx) {
        UserModel user = ctx.getUser();
        EnrollMode m = allowedMode(ctx, user);
        if (m == null) {
            ctx.success();
            return;
        }
        if (m == EnrollMode.BLOCKED) {
            blocked(ctx, user);
            return;
        }
        render(ctx, user, step(ctx, user, m), null);
    }

    @Override
    public void processAction(RequiredActionContext ctx) {
        UserModel user = ctx.getUser();
        EnrollMode m = allowedMode(ctx, user);
        if (m == null) {
            ctx.success();
            return;
        }
        if (m == EnrollMode.BLOCKED) {
            blocked(ctx, user);
            return;
        }
        MultivaluedMap<String, String> params = ctx.getHttpRequest().getDecodedFormParameters();
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        if (user.getId().equals(as.getAuthNote(NOTE_BOUND))) {
            offer(ctx, user, params.getFirst(PARAM_RECOVERY_CODES));
            return;
        }
        if (m == EnrollMode.RECOVERY && !user.getId().equals(as.getAuthNote(NOTE_PASSWORD))) {
            password(ctx, user, params.getFirst(PARAM_PASSWORD));
            return;
        }
        if (params.containsKey(PARAM_EDIT)) {
            render(ctx, user, Step.INPUT, null);
        } else if (params.containsKey(PARAM_SEND) || params.containsKey(PARAM_RESEND)) {
            send(ctx, user, m, params.containsKey(PARAM_SEND) ? params.getFirst(PARAM_PHONE) : null);
        } else if (params.containsKey(PARAM_CODE)) {
            verify(ctx, user, m, params.getFirst(PARAM_CODE));
        } else {
            render(ctx, user, step(ctx, user, m), null);
        }
    }

    /**
     * Mode yang berlaku untuk permintaan ini: {@link EnrollMode#BLOCKED} bila sesi bukan sesi tautan yang berhak atau
     * keadaan akun sudah tidak cocok; null bila aksi tidak relevan (akun sudah lengkap dan tidak sedang pemulihan,
     * mis. aksi tingkat pengguna yang tertinggal), sehingga aksi diselesaikan tanpa perubahan.
     */
    static EnrollMode allowedMode(RequiredActionContext ctx, UserModel user) {
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        if (user == null || as == null) {
            return EnrollMode.BLOCKED;
        }
        boolean verified = WaUser.verifiedPhone(user::getFirstAttribute) != null;
        boolean resetPending = WaUser.resetPending(user::getFirstAttribute);
        EnrollMode m = EnrollMode.fromNote(as.getAuthNote(NOTE_MODE), user.getId());
        if (m == null) {
            return verified && !resetPending ? null : EnrollMode.BLOCKED;
        }
        if (m == EnrollMode.BLOCKED || !user.isEnabled() || !user.isEmailVerified()
                || !as.getRequiredActions().contains(RsWaEnrollActionFactory.ID)) {
            return EnrollMode.BLOCKED;
        }
        if (user.getId().equals(as.getAuthNote(NOTE_BOUND))) {
            return m; // langkah tawaran kode pemulihan sesudah nomor terikat di sesi ini
        }
        if (m == EnrollMode.ACTIVATION) {
            // KEPUTUSAN-759 (a): UPDATE_PASSWORD dari tautan yang sama sudah selesai (Keycloak membuangnya dari aksi sesi
            // hanya bila berhasil); akun belum terikat dan tidak sedang pemulihan.
            return !as.getRequiredActions().contains(EnrollMode.UPDATE_PASSWORD) && !verified && !resetPending
                    ? m : EnrollMode.BLOCKED;
        }
        return resetPending ? m : EnrollMode.BLOCKED;
    }

    private static Step step(RequiredActionContext ctx, UserModel user, EnrollMode m) {
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        if (user.getId().equals(as.getAuthNote(NOTE_BOUND))) {
            return Step.OFFER;
        }
        if (m == EnrollMode.RECOVERY && !user.getId().equals(as.getAuthNote(NOTE_PASSWORD))) {
            return Step.PASSWORD;
        }
        if (OtpEngine.hasActiveChallenge(RsWaOtpFormAuthenticator.notes(as), Time.currentTimeMillis())
                && WaUser.pendingPhone(user::getFirstAttribute) != null) {
            return Step.CODE;
        }
        return WaUser.pendingPhone(user::getFirstAttribute) != null ? Step.CONFIRM : Step.INPUT;
    }

    private void password(RequiredActionContext ctx, UserModel user, String password) {
        if (locked(ctx, user)) {
            render(ctx, user, Step.PASSWORD, new Fail(MSG_LOCKED, null));
            return;
        }
        if (password == null || password.isEmpty()) {
            render(ctx, user, Step.PASSWORD, null);
            return;
        }
        if (user.credentialManager().isValid(UserCredentialModel.password(password))) {
            ctx.getAuthenticationSession().setAuthNote(NOTE_PASSWORD, user.getId());
            render(ctx, user, step(ctx, user, EnrollMode.RECOVERY), null);
            return;
        }
        failed(ctx, user, PasswordCredentialModel.TYPE);
        events.error(ctx, user, "password", Errors.INVALID_USER_CREDENTIALS);
        render(ctx, user, Step.PASSWORD, new Fail(MSG_PASSWORD_INVALID, PARAM_PASSWORD));
    }

    /** Kirim kode ke nomor yang diketik (bila ada) atau ke nomor pending. Nomor diketik baru disimpan bila terkirim. */
    private void send(RequiredActionContext ctx, UserModel user, EnrollMode m, String typed) {
        boolean ownInput = typed != null && !typed.isBlank();
        String recipient = ownInput ? PhoneId.normalizeLogin(typed) : WaUser.pendingPhone(user::getFirstAttribute);
        if (recipient == null) {
            render(ctx, user, Step.INPUT, ownInput ? new Fail(MSG_PHONE_INVALID, PARAM_PHONE) : null);
            return;
        }
        if (locked(ctx, user)) {
            render(ctx, user, ownInput ? Step.INPUT : Step.CONFIRM, new Fail(MSG_LOCKED, null));
            return;
        }
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        OtpEngine.SendResult r = engine.send(subject(ctx, user, recipient), RsWaOtpFormAuthenticator.notes(as),
                as.getParentSession().getId(), as.getTabId(), Time.currentTimeMillis());
        switch (r) {
            case OtpEngine.Sent s -> {
                if (ownInput) {
                    // Hanya nomor yang kodenya sudah diterima relay yang menggantikan nomor pending (ADR-032 butir 6
                    // koreksi); nomor ini tetap bukan faktor sampai kode benar.
                    user.setSingleAttribute(WaUser.ATTR_PHONE_PENDING, recipient);
                }
                render(ctx, user, Step.CODE, new Notice(RsWaOtpFormAuthenticator.MSG_SENT, s.hint(),
                        Long.toString(RsWaOtpFormAuthenticator.validMinutes(s.expiresInS()))));
            }
            case OtpEngine.Cooldown c -> render(ctx, user, ownInput ? Step.INPUT : step(ctx, user, m),
                    new Notice(RsWaOtpFormAuthenticator.MSG_WAIT, Long.toString(c.waitSeconds())));
            case OtpEngine.NotSent n -> {
                events.error(ctx, user, "not_sent_" + n.reason().name().toLowerCase(java.util.Locale.ROOT),
                        RsWaOtpFormAuthenticator.EVENT_NOT_SENT);
                render(ctx, user, ownInput ? Step.INPUT : step(ctx, user, m),
                        new Fail(RsWaOtpFormAuthenticator.MSG_NOT_SENT, null));
            }
        }
    }

    private void verify(RequiredActionContext ctx, UserModel user, EnrollMode m, String input) {
        if (locked(ctx, user)) {
            ctx.getAuthenticationSession().removeAuthNote(OtpEngine.NOTE_CHALLENGE);
            render(ctx, user, step(ctx, user, m), new Fail(MSG_LOCKED, null));
            return;
        }
        String phone = WaUser.pendingPhone(user::getFirstAttribute);
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        OtpEngine.Verify v = phone == null ? OtpEngine.Verify.NO_CHALLENGE
                : engine.verify(subject(ctx, user, phone), RsWaOtpFormAuthenticator.notes(as), input, Time.currentTimeMillis());
        if (v == OtpEngine.Verify.SUCCESS) {
            bind(ctx, user, m, phone);
            return;
        }
        failed(ctx, user, OtpPolicy.REFERENCE_CATEGORY);
        events.error(ctx, user, "code_" + RsWaOtpFormAuthenticator.reason(v), Errors.INVALID_USER_CREDENTIALS);
        render(ctx, user, step(ctx, user, m), new Fail(RsWaOtpFormAuthenticator.MSG_CODE_INVALID, PARAM_CODE));
    }

    private void bind(RequiredActionContext ctx, UserModel user, EnrollMode m, String phone) {
        boolean recovery = m == EnrollMode.RECOVERY;
        if (!notifier.bound(ctx.getSession(), ctx.getRealm(), user, PhoneId.hint(phone), recovery)) {
            // KEPUTUSAN-783/800: email pemberitahuan wajib; tanpa email nomor tidak diikat. Kode sudah terpakai.
            events.error(ctx, user, "notify_failed", Errors.EMAIL_SEND_FAILED);
            render(ctx, user, step(ctx, user, m), new Fail(MSG_BIND_FAILED, null));
            return;
        }
        user.setSingleAttribute(WaUser.ATTR_PHONE, phone);
        user.removeAttribute(WaUser.ATTR_PHONE_PENDING);
        if (recovery) {
            user.removeAttribute(WaUser.ATTR_RESET_PENDING);
            user.setSingleAttribute(WaUser.ATTR_RECOVERY_BOUND_AT, Instant.ofEpochMilli(Time.currentTimeMillis()).toString());
        }
        events.bound(ctx, user, recovery ? "recovery" : "activation");
        ctx.getAuthenticationSession().setAuthNote(NOTE_BOUND, user.getId());
        if (recoveryCodesOffered(ctx.getRealm())) {
            render(ctx, user, Step.OFFER, null);
        } else {
            ctx.success();
        }
    }

    /** Tawaran kode pemulihan (opsional, ADR-032 butir 7.1): pilih buat (aksi bawaan Keycloak) atau lewati. */
    private void offer(RequiredActionContext ctx, UserModel user, String choice) {
        if (RECOVERY_CODES_CREATE.equals(choice) && recoveryCodesOffered(ctx.getRealm())) {
            ctx.getAuthenticationSession().addRequiredAction(RECOVERY_CODES_ACTION);
            ctx.success();
        } else if (RECOVERY_CODES_SKIP.equals(choice)) {
            ctx.success();
        } else {
            render(ctx, user, Step.OFFER, null);
        }
    }

    /** Aksi bawaan kode pemulihan aktif di realm (bila tidak, tawaran tidak ditampilkan). */
    static boolean recoveryCodesOffered(RealmModel realm) {
        RequiredActionProviderModel a = realm.getRequiredActionProviderByAlias(RECOVERY_CODES_ACTION);
        return a != null && a.isEnabled();
    }

    private void blocked(RequiredActionContext ctx, UserModel user) {
        events.error(ctx, user, "blocked", Errors.NOT_ALLOWED);
        // Halaman galat tanpa formulir: alur tidak dapat dilanjutkan, tidak ada sesi atau kode otorisasi baru.
        ctx.challenge(ctx.form().setError(MSG_BLOCKED).createErrorPage(Response.Status.BAD_REQUEST));
    }

    private static OtpEngine.Subject subject(RequiredActionContext ctx, UserModel user, String recipient) {
        return new OtpEngine.Subject(ctx.getRealm().getName(), user.getId(), recipient, Purpose.ENROLL);
    }

    private static boolean locked(RequiredActionContext ctx, UserModel user) {
        RealmModel realm = ctx.getRealm();
        if (!realm.isBruteForceProtected()) {
            return false;
        }
        KeycloakSession session = ctx.getSession();
        BruteForceProtector p = session.getProvider(BruteForceProtector.class);
        return p == null || p.isTemporarilyDisabled(session, realm, user) || p.isPermanentlyLockedOut(session, realm, user);
    }

    /** Kegagalan dihitung deteksi brute force realm per akun, lintas sesi (KEPUTUSAN-758 butir 2). */
    private static void failed(RequiredActionContext ctx, UserModel user, String category) {
        RealmModel realm = ctx.getRealm();
        BruteForceProtector p = ctx.getSession().getProvider(BruteForceProtector.class);
        if (realm.isBruteForceProtected() && p != null) {
            p.failedLogin(realm, user, ctx.getConnection(), ctx.getUriInfo(), Set.of(category));
        }
    }

    private record Fail(String key, String field) {}

    private record Notice(String key, String... args) {}

    private static void render(RequiredActionContext ctx, UserModel user, Step step, Object message) {
        LoginFormsProvider f = ctx.form();
        f.setAttribute(ATTR_STEP, step.wire);
        String pending = WaUser.pendingPhone(user::getFirstAttribute);
        if (step == Step.CONFIRM || step == Step.CODE) {
            if (pending != null) {
                f.setAttribute(ATTR_HINT, PhoneId.hint(pending));
            }
        }
        if (message instanceof Fail e) {
            if (e.field() != null) {
                f.addError(new FormMessage(e.field(), e.key()));
            } else {
                f.setError(e.key());
            }
        } else if (message instanceof Notice i) {
            f.setInfo(i.key(), (Object[]) i.args());
        }
        ctx.challenge(f.createForm(TEMPLATE));
    }

    @Override
    public void close() {}
}
