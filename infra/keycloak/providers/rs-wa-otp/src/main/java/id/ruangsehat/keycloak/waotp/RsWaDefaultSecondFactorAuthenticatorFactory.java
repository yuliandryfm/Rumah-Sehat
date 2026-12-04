package id.ruangsehat.keycloak.waotp;

import java.util.List;
import org.keycloak.Config;
import org.keycloak.authentication.Authenticator;
import org.keycloak.authentication.AuthenticatorFactory;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.KeycloakSessionFactory;
import org.keycloak.provider.ProviderConfigProperty;

/**
 * Factory {@code rs-wa-default-2fa} (TD-204, KEPUTUSAN-873): hanya REQUIRED, tanpa pengaturan pengguna, tanpa
 * konfigurasi (tanpa nilai amr), tanpa keadaan.
 */
public final class RsWaDefaultSecondFactorAuthenticatorFactory implements AuthenticatorFactory {
    public static final String ID = "rs-wa-default-2fa";
    /**
     * Kategori referensi sendiri di luar kategori brute force (password, otp, recovery-authn-code), pola KEPUTUSAN-838:
     * autentikator ini tidak pernah gagal, tetapi bila suatu saat ada jalur gagal, jalur itu tidak dihitung penguncian.
     */
    static final String REFERENCE_CATEGORY = "rs-wa-default-2fa";
    private static final AuthenticationExecutionModel.Requirement[] CHOICES = {
        AuthenticationExecutionModel.Requirement.REQUIRED
    };

    @Override
    public Authenticator create(KeycloakSession session) {
        return new RsWaDefaultSecondFactorAuthenticator();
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
        return "Faktor kedua bawaan kode WhatsApp (rs-wa-default-2fa)";
    }

    @Override
    public String getReferenceCategory() {
        return REFERENCE_CATEGORY;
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
        return "Ditaruh tepat sebelum subalur faktor kedua: kode WhatsApp menjadi pilihan yang tampil lebih dulu, kode "
                + "pemulihan lewat 'Coba cara lain' (ADR-032, TD-204).";
    }

    @Override
    public List<ProviderConfigProperty> getConfigProperties() {
        return List.of();
    }
}
