package id.ruangsehat.keycloak.waotp;

import java.util.List;
import org.keycloak.Config;
import org.keycloak.authentication.Authenticator;
import org.keycloak.authentication.AuthenticatorFactory;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.KeycloakSessionFactory;
import org.keycloak.provider.ProviderConfigProperty;

/** Factory {@code rs-wa-account-guard} (B7, KEPUTUSAN-837): hanya REQUIRED, tanpa pengaturan pengguna, tanpa keadaan. */
public final class RsWaAccountGuardAuthenticatorFactory implements AuthenticatorFactory {
    public static final String ID = "rs-wa-account-guard";
    /**
     * Kategori referensi sendiri, di luar {@code DefaultBruteForceProtector.ALLOWED_AUTHENTICATION_CATEGORIES}
     * (password, otp, recovery-authn-code) 26.8.2. Tanpa kategori, {@code AuthenticationProcessor.logFailure} mengirim
     * kategori null yang dihitung brute force, sehingga penolakan berulang mengunci akun yang sedang pemulihan
     * (KEPUTUSAN-838).
     */
    static final String REFERENCE_CATEGORY = "rs-wa-guard";
    private static final AuthenticationExecutionModel.Requirement[] CHOICES = {
        AuthenticationExecutionModel.Requirement.REQUIRED
    };

    @Override
    public Authenticator create(KeycloakSession session) {
        return new RsWaAccountGuardAuthenticator();
    }

    @Override
    public void init(Config.Scope scope) {}

    @Override
    public void postInit(KeycloakSessionFactory factory) {}

    @Override
    public void close() {}

    @Override
    public String getId() {
        return ID;
    }

    @Override
    public String getDisplayType() {
        return "Penjaga akun nomor WhatsApp (rs-wa-account-guard)";
    }

    @Override
    public String getReferenceCategory() {
        return REFERENCE_CATEGORY;
    }

    @Override
    public boolean isConfigurable() {
        return true;
    }

    @Override
    public AuthenticationExecutionModel.Requirement[] getRequirementChoices() {
        return CHOICES.clone();
    }

    @Override
    public boolean isUserSetupAllowed() {
        return false;
    }

    @Override
    public String getHelpText() {
        return "Menolak akun tanpa nomor WhatsApp terverifikasi atau yang sedang pemulihan (mode session), dan juga "
                + "atur ulang password segera sesudah pemulihan (mode reset). Mode lain ditolak (ADR-032, KEPUTUSAN-837).";
    }

    @Override
    public List<ProviderConfigProperty> getConfigProperties() {
        ProviderConfigProperty p = new ProviderConfigProperty();
        p.setName(RsWaAccountGuardAuthenticator.CONFIG_MODE);
        p.setLabel("Mode penjaga");
        p.setHelpText("session (alur browser) atau reset (alur atur ulang password); nilai lain = tolak");
        p.setType(ProviderConfigProperty.LIST_TYPE);
        p.setOptions(List.of(WaUser.GUARD_SESSION, WaUser.GUARD_RESET));
        return List.of(p);
    }
}
