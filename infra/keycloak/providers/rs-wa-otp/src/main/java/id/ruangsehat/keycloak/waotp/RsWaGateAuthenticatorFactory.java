package id.ruangsehat.keycloak.waotp;

import java.util.List;
import org.keycloak.Config;
import org.keycloak.authentication.Authenticator;
import org.keycloak.authentication.AuthenticatorFactory;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.KeycloakSessionFactory;
import org.keycloak.provider.ProviderConfigProperty;

/** Factory {@code rs-wa-gate} (KEPUTUSAN-762). Tanpa konfigurasi dan tanpa keadaan. */
public final class RsWaGateAuthenticatorFactory implements AuthenticatorFactory {
    public static final String ID = "rs-wa-gate";
    private static final RsWaGateAuthenticator SINGLETON = new RsWaGateAuthenticator();
    private static final AuthenticationExecutionModel.Requirement[] CHOICES = {
        AuthenticationExecutionModel.Requirement.REQUIRED, AuthenticationExecutionModel.Requirement.DISABLED
    };

    @Override
    public Authenticator create(KeycloakSession session) {
        return SINGLETON;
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
        return "Gerbang nomor WhatsApp (rs-wa-gate)";
    }

    /** Null: kegagalan dicatat sendiri sebagai kategori password, sama dengan password salah. */
    @Override
    public String getReferenceCategory() {
        return null;
    }

    @Override
    public boolean isConfigurable() {
        return false;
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
        return "Sesudah password: tolak akun tanpa nomor WhatsApp terverifikasi atau dengan pemulihan menunggu, "
                + "seragam dengan password salah (ADR-032, KEPUTUSAN-762).";
    }

    @Override
    public List<ProviderConfigProperty> getConfigProperties() {
        return List.of();
    }
}
