package id.ruangsehat.keycloak.waotp;

import jakarta.ws.rs.core.MultivaluedMap;
import jakarta.ws.rs.core.Response;
import java.time.Instant;
import java.util.HashSet;
import java.util.List;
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
 * Required action {@code rs-wa-enroll}: mendaftarkan nomor WhatsApp (ADR-032 butir 6, 7.1, dan 7.3; A32-T5). Realm
 * {@code korporat} (HR) dan {@code pasien} (CR-048 B48-T3); realm lain gagal-tertutup lewat {@link WaRealm}.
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
 * {@code UPDATE_CREDENTIAL} (E-04), lalu tawaran kode pemulihan menurut mode realm ({@link WaRealm.RecoveryCodes}:
 * opsional untuk HR dan pasien, P32-3 B dan Q48-2 B).
 *
 * <p>Mode reverse ({@code factor-mode=reverse}, ADR-037 butir 2, TD-771): nomor diketik atau pending tetap disimpan
 * hanya sesudah relay membuat tantangan, tetapi buktinya pesan WhatsApp yang dikirim pengguna DARI nomor itu (pengirim
 * wajib sama persis dengan nomor yang didaftarkan, {@code [USER]} 2026-12-19 10:18). Halaman kirimnya templat yang sama
 * dengan login ({@link ReverseForm#TEMPLATE}, tujuan {@code enroll}); pengirim lain dihitung brute force seperti kode
 * salah; pengikatan, email pemberitahuan, dan tawaran kode pemulihan tidak berubah.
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
    /** Stempel kredensial password saat mode RECOVERY ditetapkan (R1 kontrol 2, KEPUTUSAN-841). */
    static final String NOTE_PASSWORD_STAMP = "rs-wa-enroll.pwd-stamp";
    /** Aksi tingkat pengguna yang dibuang pada mode RECOVERY/BLOCKED (R1 kontrol 1, KEPUTUSAN-841). */
    static final List<String> USER_ACTIONS_DROPPED = List.of(
            UserModel.RequiredAction.UPDATE_PASSWORD.name(), UserModel.RequiredAction.CONFIGURE_RECOVERY_AUTHN_CODES.name());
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
    /** Langkah tawaran: true bila kode pemulihan wajib di realm ini (tombol lewati tidak dirender). */
    static final String ATTR_RECOVERY_REQUIRED = "rsWaKodeWajib";

    static final String MSG_BLOCKED = "rsWaEnrollDitolak";
    static final String MSG_LOCKED = "rsWaEnrollTerkunci";
    static final String MSG_PHONE_INVALID = "rsWaEnrollNomorTidakValid";
    static final String MSG_PASSWORD_INVALID = "rsWaEnrollPasswordSalah";
    static final String MSG_BIND_FAILED = "rsWaEnrollGagalSimpan";
    static final String MSG_LINK_EXPIRED = "rsWaEnrollKedaluwarsa";
    /**
     * Catatan sesi Keycloak 26.8.2 {@code AuthenticationManager.INVALIDATE_ACTION_TOKEN} (keycloak-services tidak di
     * classpath provider): kunci token aksi {@code base64(userId).exp.nonce.actionId} yang dipasang sebelum handler
     * token dan dibaca {@code finishedRequiredActions} untuk pemeriksaan kedaluwarsa ([SRC-1601], [SRC-1638]). Wajib
     * diperiksa ulang setiap naik versi (TD-177).
     */
    static final String NOTE_ACTION_TOKEN_KEY = "INVALIDATE_ACTION_TOKEN";

    /** Langkah layar (atribut {@code rsWaStep} templat). */
    enum Step {
        PASSWORD("password"),
        CONFIRM("confirm"),
        INPUT("input"),
        CODE("code"),
        /** Mode reverse (ADR-037, TD-771): kirim pesan dari nomor yang didaftarkan; templat {@link ReverseForm#TEMPLATE}. */
        KIRIM("kirim"),
        OFFER("offer");

        final String wire;

        Step(String wire) {
            this.wire = wire;
        }
    }

    /** Atribut templat: true bila mode reverse (label dan teks langkah nomor, ADR-037). */
    static final String ATTR_REVERSE = "rsWaRv";
    /** Atribut templat halaman kirim: tujuan {@code enroll} (judul, teks, tombol ubah nomor). */
    static final String ATTR_RV_PURPOSE = "rsWaRvTujuan";

    private final OtpEngine engine;
    private final ReverseEngine reverse;
    private final EnrollNotifier notifier;
    private final EnrollEvents events;

    RsWaEnrollAction(OtpEngine engine, EnrollNotifier notifier, EnrollEvents events) {
        this(engine, null, notifier, events);
    }

    /**
     * {@code reverse} null atau mode {@code outbound} = perilaku ADR-032 tanpa perubahan (kode dikirim ke nomor). Mode
     * {@code reverse} (ADR-037 butir 2, TD-771): nomor dibuktikan dengan pesan WhatsApp yang dikirim DARI nomor itu;
     * pengirim wajib sama persis dengan nomor yang sedang didaftarkan ({@code [USER]} 2026-12-19 10:18).
     */
    RsWaEnrollAction(OtpEngine engine, ReverseEngine reverse, EnrollNotifier notifier, EnrollEvents events) {
        this.engine = engine;
        this.reverse = reverse;
        this.notifier = notifier;
        this.events = events;
    }

    private boolean reverseMode() {
        return reverse != null && reverse.enabled();
    }

    /**
     * Menetapkan mode sekali per sesi autentikasi. Pada mode {@link EnrollMode#BLOCKED} aksi sesi lain dibuang dan
     * rs-wa-enroll ditambahkan, sehingga tidak ada aksi lain (misalnya {@code UPDATE_PASSWORD} dari tautan yang tidak
     * berhak) yang berjalan sebelum penolakan, dan alur tidak dapat selesai.
     *
     * <p>R1 A32-T6 (KEPUTUSAN-841): pada setiap evaluasi dengan mode {@link EnrollMode#RECOVERY} atau {@link
     * EnrollMode#BLOCKED}, aksi tingkat pengguna {@code UPDATE_PASSWORD} dan {@code CONFIGURE_RECOVERY_AUTHN_CODES}
     * dibuang ({@link #dropUserActions}). Keycloak 26.8.2 mengevaluasi pemicu semua aksi sebelum menjalankan aksi di
     * setiap putaran dan membaca daftar aksi pengguna sesudahnya, sehingga aksi pasangan admin tidak dapat berjalan
     * sebelum rs-wa-enroll di sesi tautan pemulihan atau sesi yang ditolak. Saat mode RECOVERY ditetapkan, stempel
     * kredensial password disimpan ({@link #NOTE_PASSWORD_STAMP}) dan diperiksa ulang sebelum password dan pengikatan.
     */
    @Override
    public void evaluateTriggers(RequiredActionContext ctx) {
        UserModel user = ctx.getUser();
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        dropKcAction(as);
        if (user == null || as == null) {
            return;
        }
        EnrollMode m = EnrollMode.fromNote(as.getAuthNote(NOTE_MODE), user.getId());
        if (as.getAuthNote(NOTE_MODE) == null) {
            m = decideMode(as, user);
        }
        if (m == EnrollMode.RECOVERY || m == EnrollMode.BLOCKED) {
            dropUserActions(ctx, user);
        }
    }

    /** Menetapkan mode pertama kali di sesi ini (null bila rs-wa-enroll tidak berlaku). */
    private static EnrollMode decideMode(AuthenticationSessionModel as, UserModel user) {
        Set<String> actions = new HashSet<>(as.getRequiredActions());
        boolean tokenForUser = user.getId() != null && user.getId().equals(as.getAuthNote(DefaultActionTokenKey.ACTION_TOKEN_USER_ID));
        EnrollMode m = EnrollMode.decide(tokenForUser, actions, user.isEnabled(), WaUser.resetPending(user::getFirstAttribute),
                WaUser.verifiedPhone(user::getFirstAttribute) != null);
        if (m == null) {
            return null;
        }
        as.setAuthNote(NOTE_MODE, m.note(user.getId()));
        if (m == EnrollMode.RECOVERY) {
            String stamp = passwordStamp(user);
            if (stamp != null) {
                as.setAuthNote(NOTE_PASSWORD_STAMP, stamp);
            }
        }
        if (m == EnrollMode.BLOCKED) {
            for (String a : actions) {
                if (!RsWaEnrollActionFactory.ID.equals(a)) {
                    as.removeRequiredAction(a);
                }
            }
            as.addRequiredAction(RsWaEnrollActionFactory.ID);
        }
        return m;
    }

    /** Kontrol 1 R1: buang aksi tingkat pengguna yang dapat mengganti password atau faktor sebelum rs-wa-enroll. */
    private void dropUserActions(RequiredActionContext ctx, UserModel user) {
        Set<String> present = new HashSet<>();
        user.getRequiredActionsStream().forEach(present::add);
        boolean dropped = false;
        for (String a : USER_ACTIONS_DROPPED) {
            if (present.contains(a)) {
                user.removeRequiredAction(a);
                dropped = true;
            }
        }
        if (dropped) {
            events.error(ctx, user, "user_actions_dropped", Errors.NOT_ALLOWED);
        }
    }

    /**
     * Stempel kredensial password: ID dan {@code createdDate} (stempel ubah terakhir menurut Keycloak sendiri,
     * {@code ResetCredentialEmail.getLastChangedTimestamp}); null bila tidak ada password. Bukan rahasia; hanya catatan
     * sesi di server.
     */
    static String passwordStamp(UserModel user) {
        return user.credentialManager().getStoredCredentialsByTypeStream(PasswordCredentialModel.TYPE)
                .findFirst()
                .map(c -> c.getId() + "@" + c.getCreatedDate())
                .orElse(null);
    }

    /** Kontrol 2 R1: password tidak berubah sejak mode RECOVERY ditetapkan di sesi ini. */
    private static boolean passwordUnchanged(AuthenticationSessionModel as, UserModel user) {
        String saved = as.getAuthNote(NOTE_PASSWORD_STAMP);
        return saved != null && saved.equals(passwordStamp(user));
    }

    /** Password berubah di tengah sesi pemulihan: sesi menjadi BLOCKED, nomor tidak diikat, pemulihan tetap menunggu. */
    private void passwordChanged(RequiredActionContext ctx, UserModel user) {
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        as.setAuthNote(NOTE_MODE, EnrollMode.BLOCKED.note(user.getId()));
        as.removeAuthNote(NOTE_PASSWORD);
        events.error(ctx, user, "password_changed_in_session", Errors.NOT_ALLOWED);
        ctx.challenge(ctx.form().setError(MSG_BLOCKED).createErrorPage(Response.Status.BAD_REQUEST));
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
        } else if (reverseMode()) {
            // Mode reverse: jalur kode keluar (kirim ulang, isian kode) tidak pernah dijalankan (ADR-037 butir 12).
            reverseAction(ctx, user, m, params);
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

    private Step step(RequiredActionContext ctx, UserModel user, EnrollMode m) {
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        if (user.getId().equals(as.getAuthNote(NOTE_BOUND))) {
            return Step.OFFER;
        }
        if (m == EnrollMode.RECOVERY && !user.getId().equals(as.getAuthNote(NOTE_PASSWORD))) {
            return Step.PASSWORD;
        }
        boolean pending = WaUser.pendingPhone(user::getFirstAttribute) != null;
        if (reverseMode()) {
            if (pending && ReverseEngine.active(RsWaOtpFormAuthenticator.notes(as), Time.currentTimeMillis()) != null) {
                return Step.KIRIM;
            }
        } else if (pending && OtpEngine.hasActiveChallenge(RsWaOtpFormAuthenticator.notes(as), Time.currentTimeMillis())) {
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
        if (!passwordUnchanged(ctx.getAuthenticationSession(), user)) {
            passwordChanged(ctx, user);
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

    /**
     * O5 (KEPUTUSAN-848, syarat review td192-ulang R4 "masa tenggang"): token aksi tautan ini sudah lewat {@code exp}.
     * Keycloak memeriksa kedaluwarsa saat tautan dibuka dan baru lagi di {@code finishedRequiredActions}, sesudah semua
     * aksi selesai ([SRC-1638] c-i); tanpa pemeriksaan ini tautan yang dibuka sebelum kedaluwarsa dapat mengikat nomor
     * sesudahnya. Kunci tidak ada, rusak, atau milik pengguna lain = kedaluwarsa (gagal-tertutup).
     */
    static boolean linkExpired(AuthenticationSessionModel as, UserModel user, long nowSeconds) {
        try {
            DefaultActionTokenKey k = DefaultActionTokenKey.from(as.getAuthNote(NOTE_ACTION_TOKEN_KEY));
            return k == null || k.getExp() == null || !user.getId().equals(k.getUserId()) || nowSeconds > k.getExp();
        } catch (RuntimeException e) {
            return true;
        }
    }

    /** Tautan kedaluwarsa di tengah sesi: halaman galat tanpa kelanjutan, tantangan dibuang, nomor tidak diikat. */
    private void linkExpiredPage(RequiredActionContext ctx, UserModel user) {
        ctx.getAuthenticationSession().removeAuthNote(OtpEngine.NOTE_CHALLENGE);
        ctx.getAuthenticationSession().removeAuthNote(ReverseEngine.NOTE);
        events.error(ctx, user, "link_expired", Errors.EXPIRED_CODE);
        ctx.challenge(ctx.form().setError(MSG_LINK_EXPIRED).createErrorPage(Response.Status.BAD_REQUEST));
    }

    /** Kirim kode ke nomor yang diketik (bila ada) atau ke nomor pending. Nomor diketik baru disimpan bila terkirim. */
    private void send(RequiredActionContext ctx, UserModel user, EnrollMode m, String typed) {
        if (linkExpired(ctx.getAuthenticationSession(), user, Time.currentTimeMillis() / 1000)) {
            linkExpiredPage(ctx, user);
            return;
        }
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

    /**
     * Mode reverse (ADR-037 butir 2, TD-771). Tombol: {@code send} (nomor diketik atau nomor pending), {@code restart}
     * (buat kode baru untuk nomor pending), {@code simulate} (panel demo, hanya local/staging), {@code login} (saya sudah
     * mengirim). Kiriman tanpa tombol dari halaman kirim (pemeriksaan otomatis) = pemeriksaan status bila ada tantangan.
     */
    private void reverseAction(RequiredActionContext ctx, UserModel user, EnrollMode m, MultivaluedMap<String, String> params) {
        if (params.containsKey(PARAM_SEND)) {
            reverseStart(ctx, user, m, params.getFirst(PARAM_PHONE));
            return;
        }
        if (params.containsKey(ReverseForm.PARAM_RESTART)) {
            reverseStart(ctx, user, m, null);
            return;
        }
        OtpEngine.Notes notes = RsWaOtpFormAuthenticator.notes(ctx.getAuthenticationSession());
        long now = Time.currentTimeMillis();
        boolean manual = params.containsKey("login");
        if (params.containsKey(ReverseForm.PARAM_SIMULATE)) {
            // Hanya demo: tanpa simulator atau di production, mesin menolak tanpa memanggil relay (penjaga lapis 2).
            reverse.simulate(notes, ctx.getRealm().getName(), params.getFirst(ReverseForm.PARAM_SIM_SENDER),
                    params.getFirst(ReverseForm.PARAM_SIM_TEXT), now);
            manual = true;
        }
        if (!manual && notes.get(ReverseEngine.NOTE) == null) {
            render(ctx, user, step(ctx, user, m), null);
            return;
        }
        reverseCheck(ctx, user, m, notes, now, manual);
    }

    /** Tantangan reverse untuk nomor diketik (bila ada) atau nomor pending; nomor diketik disimpan bila tantangan dibuat. */
    private void reverseStart(RequiredActionContext ctx, UserModel user, EnrollMode m, String typed) {
        if (linkExpired(ctx.getAuthenticationSession(), user, Time.currentTimeMillis() / 1000)) {
            linkExpiredPage(ctx, user);
            return;
        }
        boolean ownInput = typed != null && !typed.isBlank();
        String recipient = ownInput ? PhoneId.normalizeLogin(typed) : WaUser.pendingPhone(user::getFirstAttribute);
        if (recipient == null) {
            render(ctx, user, Step.INPUT, ownInput ? new Fail(MSG_PHONE_INVALID, PARAM_PHONE) : null);
            return;
        }
        if (locked(ctx, user)) {
            render(ctx, user, ownInput ? Step.INPUT : step(ctx, user, m), new Fail(MSG_LOCKED, null));
            return;
        }
        OtpEngine.Notes notes = RsWaOtpFormAuthenticator.notes(ctx.getAuthenticationSession());
        ReverseEngine.Start r = reverse.start(subject(ctx, user, recipient), notes, Time.currentTimeMillis());
        switch (r) {
            case ReverseEngine.Started s -> {
                if (ownInput) {
                    // Sama dengan mode keluar: hanya nomor yang tantangannya diterima relay yang menggantikan nomor
                    // pending; nomor ini tetap bukan faktor sampai pesan dari nomor itu sendiri diterima.
                    user.setSingleAttribute(WaUser.ATTR_PHONE_PENDING, recipient);
                }
                render(ctx, user, Step.KIRIM, null);
            }
            case ReverseEngine.Cooldown c -> render(ctx, user, ownInput ? Step.INPUT : Step.KIRIM,
                    new Notice(ReverseForm.MSG_WAIT, Long.toString(c.waitSeconds())));
            case ReverseEngine.NotStarted n -> {
                events.error(ctx, user, "not_sent_reverse_" + n.reason().name().toLowerCase(Locale.ROOT),
                        RsWaOtpFormAuthenticator.EVENT_NOT_SENT);
                render(ctx, user, ownInput ? Step.INPUT : step(ctx, user, m), new Fail(ReverseForm.MSG_NOT_STARTED, null));
            }
        }
    }

    /**
     * Status tantangan reverse. Hanya {@code verified} dengan bukti MAC atas nomor pending sekarang yang mengikat nomor
     * (nomor pending yang berganti di tengah jalan membuat bukti tidak cocok). Pengirim lain atau bukti tidak sah
     * dihitung brute force kategori {@code otp} (sama dengan kode salah mode keluar); kedaluwarsa, diganti, atau dipakai
     * ulang tidak dihitung. Satu pesan seragam untuk semua penyebab tidak berlaku (ADR-037 butir 5.6).
     */
    private void reverseCheck(RequiredActionContext ctx, UserModel user, EnrollMode m, OtpEngine.Notes notes, long now,
            boolean manual) {
        if (locked(ctx, user)) {
            ReverseEngine.clear(notes);
            render(ctx, user, step(ctx, user, m), new Fail(MSG_LOCKED, null));
            return;
        }
        String phone = WaUser.pendingPhone(user::getFirstAttribute);
        if (phone == null) {
            ReverseEngine.clear(notes);
            render(ctx, user, Step.INPUT, null);
            return;
        }
        ReverseEngine.Check c = reverse.check(subject(ctx, user, phone), notes, now);
        String hint = PhoneId.hint(phone);
        switch (c) {
            case VERIFIED -> bind(ctx, user, m, phone);
            case PENDING -> render(ctx, user, Step.KIRIM, manual ? new Notice(ReverseForm.MSG_PENDING) : null);
            case RELAY_FAILED -> render(ctx, user, Step.KIRIM, new Fail(ReverseForm.MSG_CHECK_FAILED, null));
            case MISMATCH, PROOF_INVALID -> {
                failed(ctx, user, OtpPolicy.REFERENCE_CATEGORY);
                events.error(ctx, user, "reverse_" + c.name().toLowerCase(Locale.ROOT), Errors.INVALID_USER_CREDENTIALS);
                render(ctx, user, Step.KIRIM, new Fail(ReverseForm.MSG_INVALID, null, hint));
            }
            case CLOSED, NO_CHALLENGE -> render(ctx, user, Step.KIRIM, new Fail(ReverseForm.MSG_INVALID, null, hint));
        }
    }

    private void bind(RequiredActionContext ctx, UserModel user, EnrollMode m, String phone) {
        boolean recovery = m == EnrollMode.RECOVERY;
        if (linkExpired(ctx.getAuthenticationSession(), user, Time.currentTimeMillis() / 1000)) {
            linkExpiredPage(ctx, user);
            return;
        }
        if (recovery && !passwordUnchanged(ctx.getAuthenticationSession(), user)) {
            passwordChanged(ctx, user);
            return;
        }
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
        if (recoveryCodes(ctx.getRealm()) != WaRealm.RecoveryCodes.OFF) {
            render(ctx, user, Step.OFFER, null);
        } else {
            ctx.success();
        }
    }

    /**
     * Tawaran kode pemulihan (ADR-032 butir 7.1) menurut mode realm (B48-T2, Q48-2, KEPUTUSAN-1341): pilih buat (aksi
     * bawaan Keycloak) atau, hanya pada mode opsional, lewati. Pada mode wajib "lewati" ditolak (halaman tawaran lagi).
     */
    private void offer(RequiredActionContext ctx, UserModel user, String choice) {
        WaRealm.RecoveryCodes mode = recoveryCodes(ctx.getRealm());
        if (RECOVERY_CODES_CREATE.equals(choice) && mode != WaRealm.RecoveryCodes.OFF) {
            ctx.getAuthenticationSession().addRequiredAction(RECOVERY_CODES_ACTION);
            ctx.success();
        } else if (RECOVERY_CODES_SKIP.equals(choice) && mode != WaRealm.RecoveryCodes.REQUIRED) {
            ctx.success();
        } else {
            render(ctx, user, Step.OFFER, null);
        }
    }

    /** Mode kode pemulihan realm: atribut {@value WaRealm#ATTR_RECOVERY_CODES} dan keadaan aksi bawaan. */
    static WaRealm.RecoveryCodes recoveryCodes(RealmModel realm) {
        RequiredActionProviderModel a = realm.getRequiredActionProviderByAlias(RECOVERY_CODES_ACTION);
        return WaRealm.RecoveryCodes.parse(realm.getAttribute(WaRealm.ATTR_RECOVERY_CODES), a != null && a.isEnabled());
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

    private record Fail(String key, String field, Object... args) {}

    private record Notice(String key, String... args) {}

    private void render(RequiredActionContext ctx, UserModel user, Step step, Object message) {
        LoginFormsProvider f = ctx.form();
        f.setAttribute(ATTR_STEP, step.wire);
        f.setAttribute(ATTR_REVERSE, reverseMode());
        String pending = WaUser.pendingPhone(user::getFirstAttribute);
        if (step == Step.OFFER) {
            f.setAttribute(ATTR_RECOVERY_REQUIRED, recoveryCodes(ctx.getRealm()) == WaRealm.RecoveryCodes.REQUIRED);
        }
        if (step == Step.CONFIRM || step == Step.CODE) {
            if (pending != null) {
                f.setAttribute(ATTR_HINT, PhoneId.hint(pending));
            }
        }
        boolean kirim = step == Step.KIRIM && reverseMode();
        if (kirim) {
            // Halaman kirim bersama login (ADR-037 butir 3a): token hanya di href tautan wa.me; petunjuk = empat digit
            // terakhir nomor yang sedang didaftarkan (bukan nomor terverifikasi lama).
            f.setAttribute(ATTR_RV_PURPOSE, Purpose.ENROLL.wire());
            ReverseForm.attributes(f, pending == null ? null : PhoneId.hint(pending), reverse,
                    RsWaOtpFormAuthenticator.notes(ctx.getAuthenticationSession()), ctx.getRealm().getName(),
                    Time.currentTimeMillis());
        }
        if (message instanceof Fail e) {
            if (e.field() != null) {
                f.addError(new FormMessage(e.field(), e.key()));
            } else {
                f.setError(e.key(), e.args());
            }
        } else if (message instanceof Notice i) {
            f.setInfo(i.key(), (Object[]) i.args());
        }
        ctx.challenge(f.createForm(kirim ? ReverseForm.TEMPLATE : TEMPLATE));
    }

    @Override
    public void close() {}
}
