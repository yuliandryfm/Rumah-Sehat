package id.ruangsehat.keycloak.waotp;

import java.util.List;
import org.keycloak.Config;
import org.keycloak.authentication.Authenticator;
import org.keycloak.authentication.AuthenticatorFactory;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.KeycloakSessionFactory;
import org.keycloak.models.credential.PasswordCredentialModel;
import org.keycloak.provider.ProviderConfigProperty;
import org.keycloak.provider.ProviderFactory;

/**
 * Factory {@code rs-wa-gate} (KEPUTUSAN-762, KEPUTUSAN-796): formulir password bawaan Keycloak ditambah gerbang nomor
 * WhatsApp; di alur menggantikan {@code auth-username-password-form}, selalu sebelum {@code rs-wa-otp-form}. Tanpa
 * konfigurasi dan tanpa keadaan.
 */
public final class RsWaGateAuthenticatorFactory implements AuthenticatorFactory {
    public static final String ID = "rs-wa-gate";
    /** {@code UsernamePasswordFormFactory.PROVIDER_ID} Keycloak 26.8.2. */
    static final String PASSWORD_FORM_ID = "auth-username-password-form";
    private static final AuthenticationExecutionModel.Requirement[] CHOICES = {
        AuthenticationExecutionModel.Requirement.REQUIRED
    };

    /** Autentikator password bawaan dibuat per sesi lewat factory-nya; tanpa factory itu gagal-tertutup. */
    @Override
    public Authenticator create(KeycloakSession session) {
        ProviderFactory<?> f = session.getKeycloakSessionFactory().getProviderFactory(Authenticator.class, PASSWORD_FORM_ID);
        if (!(f instanceof AuthenticatorFactory password)) {
            throw new IllegalStateException("rs-wa-gate: autentikator " + PASSWORD_FORM_ID + " tidak tersedia");
        }
        return new RsWaGateAuthenticator(password.create(session));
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
        return "Username Password Form + gerbang nomor WhatsApp (rs-wa-gate)";
    }

    /** Sama dengan formulir password bawaan: kegagalan dihitung brute force dengan kategori {@code password}. */
    @Override
    public String getReferenceCategory() {
        return PasswordCredentialModel.TYPE;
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
        return "Formulir password bawaan; sesudah password valid, akun tanpa nomor WhatsApp terverifikasi atau dengan "
                + "pemulihan menunggu ditolak persis seperti password salah (ADR-032, KEPUTUSAN-762, KEPUTUSAN-796).";
    }

    @Override
    public List<ProviderConfigProperty> getConfigProperties() {
        return List.of();
    }
}
