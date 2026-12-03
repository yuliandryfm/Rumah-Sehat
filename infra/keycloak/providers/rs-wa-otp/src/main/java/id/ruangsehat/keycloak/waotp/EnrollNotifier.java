package id.ruangsehat.keycloak.waotp;

import java.lang.System.Logger.Level;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import org.keycloak.email.EmailException;
import org.keycloak.email.EmailTemplateProvider;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.UserModel;

/**
 * Email pemberitahuan sesudah nomor WhatsApp terverifikasi dan terikat (KEPUTUSAN-783, KEPUTUSAN-759 d, NIST SP 800-63B-4
 * §4.1.2.1 dan §4.2; KEPUTUSAN-800). Dikirim Keycloak lewat SMTP realm (jalur ADR-026) ke alamat akun yang tersimpan di
 * Keycloak, dengan templat tema email realm. Isi hanya empat digit terakhir nomor; nomor lengkap, kode, dan tautan tidak
 * pernah ada di email.
 */
interface EnrollNotifier {
    String SUBJECT = "rsWaNomorTerdaftarSubject";
    String TEMPLATE = "rs-wa-nomor-terdaftar.ftl";
    String ATTR_HINT = "rsWaHint";
    String ATTR_RECOVERY = "rsWaPemulihan";

    /**
     * Kirim email; false bila gagal (pengikatan dibatalkan oleh pemanggil, gagal-tertutup).
     *
     * @param hint empat digit terakhir nomor
     * @param recovery true bila nomor terikat lewat tautan pemulihan
     */
    boolean bound(KeycloakSession session, RealmModel realm, UserModel user, String hint, boolean recovery);

    EnrollNotifier KEYCLOAK = new EnrollNotifier() {
        private static final System.Logger LOG = System.getLogger(EnrollNotifier.class.getName());

        @Override
        public boolean bound(KeycloakSession session, RealmModel realm, UserModel user, String hint, boolean recovery) {
            Map<String, Object> attrs = new HashMap<>();
            attrs.put(ATTR_HINT, hint);
            attrs.put(ATTR_RECOVERY, recovery);
            try {
                session.getProvider(EmailTemplateProvider.class).setRealm(realm).setUser(user).send(SUBJECT, List.of(),
                        TEMPLATE, attrs);
                return true;
            } catch (EmailException | RuntimeException e) {
                // Hanya kelas galat: pesan galat SMTP dapat memuat alamat penerima.
                LOG.log(Level.WARNING, "rs-wa-enroll: email pemberitahuan gagal ({0}); nomor tidak diikat",
                        e.getClass().getSimpleName());
                return false;
            }
        }
    };
}
