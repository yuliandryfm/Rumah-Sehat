package id.ruangsehat.keycloak.waotp;

import java.lang.System.Logger.Level;
import java.util.List;
import java.util.Objects;
import java.util.stream.Collectors;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.authentication.Authenticator;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.UserModel;

/**
 * Faktor kedua bawaan kode WhatsApp {@code rs-wa-default-2fa} (TD-204, KEPUTUSAN-872–874). Keycloak 26.8.2 menaruh
 * pilihan berbasis kredensial tersimpan (kode pemulihan) di depan daftar ALTERNATIVE dan menjalankan pilihan pertama,
 * kecuali catatan sesi {@code current.authentication.execution} menunjuk pilihan lain (SRC-1671–1673). Autentikator ini
 * berjalan tepat sebelum subalur faktor kedua dan mengisi catatan itu dengan eksekusi {@code rs-wa-otp-form} subalur
 * tersebut, sehingga kode WhatsApp tampil lebih dulu dan kode pemulihan tetap tersedia lewat "Coba cara lain".
 *
 * <p>Daftar pilihan, validasi pilihan, pemeriksaan kode, brute force, dan amr tidak disentuh. Catatan hanya ditulis di
 * {@link #authenticate} (sekali per sesi autentikasi; eksekusi lalu berstatus SUCCESS). Susunan alur yang tidak sesuai
 * (F4 review TD-204) tidak menggagalkan login: catatan tidak ditulis, satu WARNING konstan dicatat, dan urutan bawaan
 * Keycloak berlaku (keamanan alur tidak bergantung pada urutan; keycloak-check S11 gagal bila WARNING muncul).
 */
final class RsWaDefaultSecondFactorAuthenticator implements Authenticator {
    /**
     * {@code AuthenticationProcessor.CURRENT_AUTHENTICATION_EXECUTION} Keycloak 26.8.2 (SRC-1673). Ditulis sebagai literal
     * karena keycloak-services tidak ada di classpath provider (KEPUTUSAN-875); maknanya dibuktikan keycloak-check.
     */
    static final String NOTE_CURRENT_EXECUTION = "current.authentication.execution";
    /** Pesan WARNING konstan tanpa data pengguna atau ID (P-1 review TD-204). */
    static final String WARN_LAYOUT = "rs-wa-default-2fa: susunan alur tidak sesuai, catatan tidak ditulis; urutan bawaan Keycloak dipakai";

    private static final System.Logger LOG = System.getLogger(RsWaDefaultSecondFactorAuthenticator.class.getName());

    @Override
    public void authenticate(AuthenticationFlowContext ctx) {
        UserModel user = ctx.getUser();
        if (user != null && WaUser.verifiedPhone(user::getFirstAttribute) != null && !WaUser.resetPending(user::getFirstAttribute)) {
            String target = target(ctx.getRealm(), ctx.getExecution());
            if (target == null) {
                LOG.log(Level.WARNING, WARN_LAYOUT);
            } else {
                ctx.getAuthenticationSession().setAuthNote(NOTE_CURRENT_EXECUTION, target);
            }
        }
        ctx.success();
    }

    /** Tidak ada formulir; POST yang diarahkan ke eksekusi ini tidak menulis catatan apa pun. */
    @Override
    public void action(AuthenticationFlowContext ctx) {
        ctx.success();
    }

    /**
     * ID eksekusi {@code rs-wa-otp-form} target, atau null bila susunan tidak sesuai. Aturan (F4 review TD-204): saudara
     * langsung berikutnya menurut urutan {@code getAuthenticationExecutionsStream} (urutan yang sama dipakai
     * DefaultAuthenticationFlow) wajib subalur REQUIRED yang memuat tepat satu anak langsung {@code rs-wa-otp-form}, dan
     * anak itu ALTERNATIVE.
     */
    static String target(RealmModel realm, AuthenticationExecutionModel self) {
        if (realm == null || self == null || self.getParentFlow() == null || self.getId() == null) {
            return null;
        }
        List<AuthenticationExecutionModel> siblings = realm.getAuthenticationExecutionsStream(self.getParentFlow())
                .collect(Collectors.toList());
        int i = -1;
        for (int j = 0; j < siblings.size(); j++) {
            if (self.getId().equals(siblings.get(j).getId())) {
                i = j;
                break;
            }
        }
        if (i < 0 || i + 1 >= siblings.size()) {
            return null;
        }
        AuthenticationExecutionModel next = siblings.get(i + 1);
        if (!next.isAuthenticatorFlow() || !next.isRequired() || next.getFlowId() == null) {
            return null;
        }
        List<AuthenticationExecutionModel> wa = realm.getAuthenticationExecutionsStream(next.getFlowId())
                .filter(e -> !e.isAuthenticatorFlow() && Objects.equals(RsWaOtpFormAuthenticatorFactory.ID, e.getAuthenticator()))
                .collect(Collectors.toList());
        if (wa.size() != 1 || !wa.get(0).isAlternative() || wa.get(0).getId() == null) {
            return null;
        }
        return wa.get(0).getId();
    }

    @Override
    public boolean requiresUser() {
        return true;
    }

    @Override
    public boolean configuredFor(KeycloakSession session, RealmModel realm, UserModel user) {
        return true;
    }

    @Override
    public void setRequiredActions(KeycloakSession session, RealmModel realm, UserModel user) {}

    @Override
    public void close() {}
}
