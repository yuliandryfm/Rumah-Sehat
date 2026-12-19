package id.ruangsehat.keycloak.waotp;

import jakarta.ws.rs.core.MultivaluedMap;
import java.lang.System.Logger.Level;
import java.util.Locale;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.authentication.AuthenticationFlowError;
import org.keycloak.common.util.Time;
import org.keycloak.events.Errors;
import org.keycloak.forms.login.LoginFormsProvider;
import org.keycloak.models.UserModel;

/**
 * Halaman reverse OTP {@code rs-wa-otp-form} saat {@code factor-mode=reverse} (ADR-037, CR-062). Logika ada di
 * {@link ReverseEngine}; kelas ini hanya menerjemahkan ke API Keycloak.
 *
 * <p>Token tidak pernah diberikan ke templat sebagai teks: templat hanya menerima tautan {@code wa.me} utuh
 * ({@code rsWaRvTautan}), petunjuk empat digit terakhir, sisa umur, dan bendera panel simulator (ADR-037 butir 3a).
 * Pesan dari nomor lain atau bukti tidak sah memakai {@code failureChallenge} (dihitung deteksi brute force); halaman
 * memakai satu pesan seragam untuk semua penyebab tantangan tidak berlaku (ADR-037 butir 5.6).
 */
final class ReverseForm {
    static final String TEMPLATE = "login-rs-wa-kirim.ftl";
    static final String PARAM_RESTART = "restart";
    static final String PARAM_SIMULATE = "simulate";
    static final String PARAM_SIM_SENDER = "sim_sender";
    static final String PARAM_SIM_TEXT = "sim_text";
    static final String MSG_INVALID = "rsWaRvTidakBerlaku";
    static final String MSG_NOT_STARTED = "rsWaRvBelumSiap";
    static final String MSG_WAIT = "rsWaRvTunggu";
    static final String MSG_PENDING = "rsWaRvBelumDiterima";
    static final String MSG_CHECK_FAILED = "rsWaRvBelumDapatDiperiksa";

    private static final System.Logger LOG = System.getLogger(ReverseForm.class.getName());

    private ReverseForm() {}

    static void authenticate(AuthenticationFlowContext ctx, UserModel user, ReverseEngine engine, AuthEvents events) {
        OtpEngine.Notes notes = RsWaOtpFormAuthenticator.notes(ctx.getAuthenticationSession());
        long now = Time.currentTimeMillis();
        if (ReverseEngine.active(notes, now) != null) {
            // Muat ulang halaman tidak membuat tantangan baru.
            ctx.challenge(form(ctx, user, engine, notes, now).createForm(TEMPLATE));
            return;
        }
        start(ctx, user, engine, events, notes, now);
    }

    static void action(AuthenticationFlowContext ctx, UserModel user, ReverseEngine engine, AuthEvents events) {
        OtpEngine.Notes notes = RsWaOtpFormAuthenticator.notes(ctx.getAuthenticationSession());
        long now = Time.currentTimeMillis();
        MultivaluedMap<String, String> params = ctx.getHttpRequest().getDecodedFormParameters();
        if (params.containsKey(PARAM_RESTART)) {
            start(ctx, user, engine, events, notes, now);
            return;
        }
        boolean manual = params.containsKey("login");
        if (params.containsKey(PARAM_SIMULATE)) {
            // Hanya demo: tanpa simulator atau di production, engine menolak tanpa memanggil relay.
            engine.simulate(notes, ctx.getRealm().getName(), params.getFirst(PARAM_SIM_SENDER),
                    params.getFirst(PARAM_SIM_TEXT), now);
            manual = true;
        }
        OtpEngine.Subject subject = RsWaOtpFormAuthenticator.subject(ctx, user);
        ReverseEngine.Check c = engine.check(subject, notes, now);
        switch (c) {
            case VERIFIED -> ctx.success(OtpPolicy.REFERENCE_CATEGORY);
            case PENDING -> {
                LoginFormsProvider f = form(ctx, user, engine, notes, now);
                if (manual) {
                    f.setInfo(MSG_PENDING);
                }
                ctx.challenge(f.createForm(TEMPLATE));
            }
            case RELAY_FAILED -> ctx.challenge(form(ctx, user, engine, notes, now).setError(MSG_CHECK_FAILED)
                    .createForm(TEMPLATE));
            case MISMATCH, PROOF_INVALID -> {
                events.error(ctx, user, RsWaOtpFormAuthenticator.EVENT_REASON, "reverse_" + reason(c),
                        Errors.INVALID_USER_CREDENTIALS);
                ctx.failureChallenge(AuthenticationFlowError.INVALID_CREDENTIALS,
                        form(ctx, user, engine, notes, now).setError(MSG_INVALID, hint(user)).createForm(TEMPLATE));
            }
            case CLOSED, NO_CHALLENGE -> ctx.challenge(form(ctx, user, engine, notes, now)
                    .setError(MSG_INVALID, hint(user)).createForm(TEMPLATE));
        }
    }

    private static void start(AuthenticationFlowContext ctx, UserModel user, ReverseEngine engine, AuthEvents events,
            OtpEngine.Notes notes, long now) {
        ReverseEngine.Start r = engine.start(RsWaOtpFormAuthenticator.subject(ctx, user), notes, now);
        LoginFormsProvider f = form(ctx, user, engine, notes, now);
        switch (r) {
            case ReverseEngine.Started s -> {}
            case ReverseEngine.Cooldown c -> f.setInfo(MSG_WAIT, Long.toString(c.waitSeconds()));
            case ReverseEngine.NotStarted n -> {
                LOG.log(Level.WARNING, "rs-wa-otp-form: tantangan reverse tidak dibuat, alasan {0}", n.reason().name());
                events.errorCopy(ctx, user, RsWaOtpFormAuthenticator.EVENT_REASON,
                        "reverse_" + n.reason().name().toLowerCase(Locale.ROOT), RsWaOtpFormAuthenticator.EVENT_NOT_SENT);
                f.setError(MSG_NOT_STARTED);
            }
        }
        ctx.challenge(f.createForm(TEMPLATE));
    }

    private static LoginFormsProvider form(AuthenticationFlowContext ctx, UserModel user, ReverseEngine engine,
            OtpEngine.Notes notes, long now) {
        return attributes(ctx.form(), hint(user), engine, notes, ctx.getRealm().getName(), now);
    }

    /**
     * Atribut templat bersama halaman login dan pendaftaran nomor ({@code rs-wa-enroll}, TD-771). Token hanya masuk lewat
     * tautan {@code wa.me} utuh; panel simulator hanya bila catatan menyatakan simulator dan lingkungan
     * {@code local}/{@code staging} (penjaga lapis 2). {@code hint} = empat digit terakhir nomor yang wajib menjadi
     * pengirim (nomor terverifikasi untuk login, nomor yang sedang didaftarkan untuk enroll), atau null.
     */
    static LoginFormsProvider attributes(LoginFormsProvider f, String hint, ReverseEngine engine, OtpEngine.Notes notes,
            String realm, long now) {
        if (hint != null) {
            f.setAttribute("rsWaHint", hint);
        }
        ReverseRecord rec = ReverseEngine.active(notes, now);
        f.setAttribute("rsWaRvAktif", rec != null);
        if (rec != null) {
            f.setAttribute("rsWaRvSisaDetik", Long.toString(Math.max(1, (rec.expiresAtMillis() - now + 999) / 1000)));
            String link = ReverseEngine.link(engine.businessNumber(), ReverseEngine.message(rec.purpose(), realm, rec.token()));
            if (link != null) {
                f.setAttribute("rsWaRvTautan", link);
            }
            f.setAttribute("rsWaRvSimulator", rec.simulator() && engine.deployEnv().allowsStaticSender());
        } else {
            f.setAttribute("rsWaRvSimulator", false);
        }
        return f;
    }

    private static String hint(UserModel user) {
        String phone = WaUser.recipient(user::getFirstAttribute);
        return phone == null ? null : PhoneId.hint(phone);
    }

    private static String reason(ReverseEngine.Check c) {
        return c.name().toLowerCase(Locale.ROOT);
    }
}
