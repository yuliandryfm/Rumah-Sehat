package id.ruangsehat.keycloak.waotp;

import jakarta.ws.rs.core.MultivaluedMap;
import jakarta.ws.rs.core.Response;
import java.lang.System.Logger.Level;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.authentication.AuthenticationFlowError;
import org.keycloak.authentication.Authenticator;
import org.keycloak.common.util.Time;
import org.keycloak.events.Errors;
import org.keycloak.forms.login.LoginFormsProvider;
import org.keycloak.models.AuthenticatorConfigModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.UserModel;
import org.keycloak.models.utils.FormMessage;
import org.keycloak.sessions.AuthenticationSessionModel;

/**
 * Faktor kedua kode WhatsApp {@code rs-wa-otp-form} (ADR-032 butir 3 dan 4, A32-T4). Logika ada di {@link OtpEngine};
 * kelas ini hanya menerjemahkan ke API Keycloak. Kode salah memakai {@code failureChallenge}, sehingga dihitung
 * perlindungan brute force Keycloak dengan kategori {@code otp} (KEPUTUSAN-761). Kode, nomor, MAC, dan salt tidak
 * pernah masuk event atau log; event hanya memuat kelas alasan.
 */
final class RsWaOtpFormAuthenticator implements Authenticator {
    static final String TEMPLATE = "login-rs-wa-otp.ftl";
    static final String PARAM_CODE = "otp";
    static final String PARAM_RESEND = "resend";
    static final String CONFIG_PURPOSE = "rs-wa-purpose";
    /** Detail event alasan internal (tanpa nilai). */
    static final String EVENT_REASON = "rs_wa_reason";
    static final String EVENT_NOT_SENT = "rs_wa_otp_not_sent";
    /** Pesan seragam untuk akun terkunci (teks sama dengan password salah, tema ruang-sehat). */
    static final String MSG_UNIFORM = "invalidUserMessage";
    static final String MSG_CODE_INVALID = "rsWaKodeTidakBerlaku";
    static final String MSG_NOT_SENT = "rsWaKodeBelumTerkirim";
    static final String MSG_SENT = "rsWaKodeTerkirim";
    static final String MSG_WAIT = "rsWaTungguKirimUlang";

    private static final System.Logger LOG = System.getLogger(RsWaOtpFormAuthenticator.class.getName());

    private final OtpEngine engine;
    private final ReverseEngine reverse;
    private final AuthEvents events;

    RsWaOtpFormAuthenticator(OtpEngine engine) {
        this(engine, null, AuthEvents.KEYCLOAK);
    }

    RsWaOtpFormAuthenticator(OtpEngine engine, AuthEvents events) {
        this(engine, null, events);
    }

    /** {@code reverse} null atau mode {@code outbound} = perilaku ADR-032 tanpa perubahan (ADR-037 butir 12). */
    RsWaOtpFormAuthenticator(OtpEngine engine, ReverseEngine reverse, AuthEvents events) {
        this.engine = engine;
        this.reverse = reverse;
        this.events = events;
    }

    private boolean reverseMode() {
        return reverse != null && reverse.enabled();
    }

    @Override
    public void authenticate(AuthenticationFlowContext ctx) {
        UserModel user = ctx.getUser();
        if (locked(ctx, user)) {
            return;
        }
        if (reverseMode()) {
            ReverseForm.authenticate(ctx, user, reverse, events);
            return;
        }
        OtpEngine.Notes notes = notes(ctx.getAuthenticationSession());
        long now = Time.currentTimeMillis();
        if (OtpEngine.hasActiveChallenge(notes, now)) {
            // Muat ulang halaman tidak mengirim kode baru; kirim ulang hanya lewat tombol (jeda 60 detik).
            ctx.challenge(form(ctx, user).createForm(TEMPLATE));
            return;
        }
        render(ctx, user, send(ctx, user, notes, now));
    }

    @Override
    public void action(AuthenticationFlowContext ctx) {
        UserModel user = ctx.getUser();
        if (locked(ctx, user)) {
            return;
        }
        if (reverseMode()) {
            ReverseForm.action(ctx, user, reverse, events);
            return;
        }
        OtpEngine.Notes notes = notes(ctx.getAuthenticationSession());
        long now = Time.currentTimeMillis();
        MultivaluedMap<String, String> params = ctx.getHttpRequest().getDecodedFormParameters();
        if (params.containsKey(PARAM_RESEND)) {
            render(ctx, user, send(ctx, user, notes, now));
            return;
        }
        OtpEngine.Verify v = engine.verify(subject(ctx, user), notes, params.getFirst(PARAM_CODE), now);
        if (v == OtpEngine.Verify.SUCCESS) {
            ctx.success(OtpPolicy.REFERENCE_CATEGORY);
            return;
        }
        events.error(ctx, user, EVENT_REASON, reason(v), Errors.INVALID_USER_CREDENTIALS);
        Response challenge = form(ctx, user).addError(new FormMessage(PARAM_CODE, MSG_CODE_INVALID)).createForm(TEMPLATE);
        ctx.failureChallenge(AuthenticationFlowError.INVALID_CREDENTIALS, challenge);
    }

    private OtpEngine.SendResult send(AuthenticationFlowContext ctx, UserModel user, OtpEngine.Notes notes, long now) {
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        return engine.send(subject(ctx, user), notes, as.getParentSession().getId(), as.getTabId(), now);
    }

    private void render(AuthenticationFlowContext ctx, UserModel user, OtpEngine.SendResult r) {
        LoginFormsProvider f = form(ctx, user);
        switch (r) {
            case OtpEngine.Sent s -> f.setInfo(MSG_SENT, s.hint(), Long.toString(validMinutes(s.expiresInS())));
            case OtpEngine.Cooldown c -> f.setInfo(MSG_WAIT, Long.toString(c.waitSeconds()));
            case OtpEngine.NotSent n -> {
                // Tanpa jalan pintas: halaman tetap meminta kode, verifikasi tanpa tantangan aktif selalu gagal.
                LOG.log(Level.WARNING, "rs-wa-otp-form: kode tidak terkirim, alasan {0}", n.reason().name());
                events.errorCopy(ctx, user, EVENT_REASON, n.reason().name().toLowerCase(java.util.Locale.ROOT), EVENT_NOT_SENT);
                f.setError(MSG_NOT_SENT);
            }
        }
        ctx.challenge(f.createForm(TEMPLATE));
    }

    /** Umur kode dalam menit, dibulatkan ke atas (relay: 1..300 detik), untuk pesan "Kode berlaku N menit". */
    static long validMinutes(long expiresInS) {
        return Math.max(1, (expiresInS + 59) / 60);
    }

    private static LoginFormsProvider form(AuthenticationFlowContext ctx, UserModel user) {
        String phone = WaUser.verifiedPhone(user::getFirstAttribute);
        LoginFormsProvider f = ctx.form();
        if (phone != null) {
            f.setAttribute("rsWaHint", PhoneId.hint(phone));
        }
        return f;
    }

    /** Akun terkunci brute force: tidak ada kode dikirim atau diperiksa; pesan seragam. */
    private boolean locked(AuthenticationFlowContext ctx, UserModel user) {
        RealmModel realm = ctx.getRealm();
        KeycloakSession session = ctx.getSession();
        if (!realm.isBruteForceProtected() || !(ctx.getProtector().isTemporarilyDisabled(session, realm, user)
                || ctx.getProtector().isPermanentlyLockedOut(session, realm, user))) {
            return false;
        }
        ctx.getAuthenticationSession().removeAuthNote(OtpEngine.NOTE_CHALLENGE);
        ctx.getAuthenticationSession().removeAuthNote(ReverseEngine.NOTE);
        events.error(ctx, user, null, null, Errors.USER_TEMPORARILY_DISABLED);
        ctx.forceChallenge(ctx.form().setError(MSG_UNIFORM).createForm(reverseMode() ? ReverseForm.TEMPLATE : TEMPLATE));
        return true;
    }

    static OtpEngine.Subject subject(AuthenticationFlowContext ctx, UserModel user) {
        AuthenticatorConfigModel cfg = ctx.getAuthenticatorConfig();
        String p = cfg == null || cfg.getConfig() == null ? null : cfg.getConfig().get(CONFIG_PURPOSE);
        Purpose purpose = p == null ? Purpose.LOGIN : Purpose.parse(p);
        if (purpose == Purpose.ENROLL) {
            // enroll hanya untuk nomor yang sedang didaftarkan di rs-wa-enroll (anggaran per nomor kelas enroll di relay,
            // KEPUTUSAN-785); konfigurasi eksekusi yang menyetelnya di sini gagal-tertutup (Subject tidak sah).
            purpose = null;
        }
        return new OtpEngine.Subject(ctx.getRealm().getName(), user.getId(), WaUser.recipient(user::getFirstAttribute), purpose);
    }

    static String reason(OtpEngine.Verify v) {
        return v.name().toLowerCase(java.util.Locale.ROOT);
    }

    static OtpEngine.Notes notes(AuthenticationSessionModel as) {
        return new OtpEngine.Notes() {
            @Override
            public String get(String key) {
                return as.getAuthNote(key);
            }

            @Override
            public void set(String key, String value) {
                as.setAuthNote(key, value);
            }

            @Override
            public void remove(String key) {
                as.removeAuthNote(key);
            }
        };
    }

    @Override
    public boolean requiresUser() {
        return true;
    }

    /** Hanya {@code rs_wa_phone} terverifikasi (ADR-032 butir 6); nomor pending tidak pernah dibaca. */
    @Override
    public boolean configuredFor(KeycloakSession session, RealmModel realm, UserModel user) {
        return WaUser.verifiedPhone(user::getFirstAttribute) != null;
    }

    @Override
    public void setRequiredActions(KeycloakSession session, RealmModel realm, UserModel user) {
        // Pendaftaran nomor milik required action rs-wa-enroll (A32-T5).
    }

    @Override
    public void close() {}
}
