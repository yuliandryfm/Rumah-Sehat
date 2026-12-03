package id.ruangsehat.keycloak.waotp;

import java.io.IOException;
import java.lang.System.Logger.Level;
import java.security.GeneralSecurityException;
import java.security.SecureRandom;
import java.util.List;
import org.keycloak.Config;
import org.keycloak.authentication.Authenticator;
import org.keycloak.authentication.AuthenticatorFactory;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.KeycloakSessionFactory;
import org.keycloak.provider.ProviderConfigProperty;

/**
 * Factory {@code rs-wa-otp-form}. Opsi SPI dibaca sekali saat start (KEPUTUSAN-793); konfigurasi tidak sah tidak
 * menggagalkan start Keycloak, tetapi setiap pengiriman kode gagal-tertutup ({@code CONFIG_INVALID}). Log hanya menyebut
 * nama opsi.
 */
public final class RsWaOtpFormAuthenticatorFactory implements AuthenticatorFactory {
    public static final String ID = "rs-wa-otp-form";
    private static final System.Logger LOG = System.getLogger(RsWaOtpFormAuthenticatorFactory.class.getName());
    private static final AuthenticationExecutionModel.Requirement[] CHOICES = {
        AuthenticationExecutionModel.Requirement.REQUIRED, AuthenticationExecutionModel.Requirement.DISABLED
    };

    private volatile OtpEngine engine;

    @Override
    public void init(Config.Scope scope) {
        engine = engine(scope::get, new SecureRandom());
    }

    /** Mesin OTP dari opsi; dipisah agar dapat diuji tanpa Keycloak. */
    static OtpEngine engine(java.util.function.Function<String, String> option, SecureRandom random) {
        WaOtpSettings.Parsed parsed = WaOtpSettings.parse(option);
        RelayClient relay = (key, req) -> new RelayClient.Failed("config");
        if (parsed instanceof WaOtpSettings.Ok ok) {
            try {
                relay = HttpRelayClient.create(ok.settings(), OtpPolicy.RELAY_TIMEOUT);
            } catch (IOException | GeneralSecurityException e) {
                parsed = new WaOtpSettings.Invalid(ok.settings().deployEnv(), WaOtpSettings.OPT_RELAY_CA_FILE);
            }
        }
        if (parsed instanceof WaOtpSettings.Invalid inv) {
            LOG.log(Level.WARNING, "rs-wa-otp-form: konfigurasi tidak sah (opsi {0}); kode WhatsApp tidak akan terkirim",
                    inv.option());
        } else if (parsed instanceof WaOtpSettings.Ok ok) {
            LOG.log(Level.INFO, "rs-wa-otp-form: siap, deploy-env {0}, kunci {1}",
                    ok.settings().deployEnv().name().toLowerCase(java.util.Locale.ROOT), ok.settings().macKeys().keySet());
        }
        return new OtpEngine(parsed, relay, random);
    }

    /** Mesin OTP yang dipakai bersama rs-wa-enroll (KEPUTUSAN-798); null sebelum {@link #init}. */
    OtpEngine engine() {
        return engine;
    }

    @Override
    public Authenticator create(KeycloakSession session) {
        return new RsWaOtpFormAuthenticator(engine);
    }

    @Override
    public void postInit(KeycloakSessionFactory factory) {}

    @Override
    public void close() {
        OtpEngine e = engine;
        if (e != null) {
            e.close();
        }
    }

    @Override
    public String getId() {
        return ID;
    }

    @Override
    public String getDisplayType() {
        return "Kode WhatsApp (rs-wa-otp-form)";
    }

    @Override
    public String getReferenceCategory() {
        return OtpPolicy.REFERENCE_CATEGORY;
    }

    @Override
    public boolean isConfigurable() {
        return true;
    }

    @Override
    public AuthenticationExecutionModel.Requirement[] getRequirementChoices() {
        return CHOICES.clone();
    }

    /** False: akun tanpa nomor ditolak gerbang rs-wa-gate, tidak pernah diarahkan ke pendaftaran (KEPUTUSAN-762 e). */
    @Override
    public boolean isUserSetupAllowed() {
        return false;
    }

    @Override
    public String getHelpText() {
        return "Faktor kedua: kode sekali pakai lewat WhatsApp dari otp-relay (ADR-032).";
    }

    @Override
    public List<ProviderConfigProperty> getConfigProperties() {
        ProviderConfigProperty p = new ProviderConfigProperty(RsWaOtpFormAuthenticator.CONFIG_PURPOSE, "Tujuan",
                "login (alur browser) atau reset (alur atur ulang kredensial).", ProviderConfigProperty.LIST_TYPE,
                Purpose.LOGIN.wire(), Purpose.LOGIN.wire(), Purpose.RESET.wire());
        return List.of(p);
    }

    @Override
    public List<ProviderConfigProperty> getConfigMetadata() {
        return List.of(
                opt(WaOtpSettings.OPT_DEPLOY_ENV, "local, staging, atau production; nilai lain dibaca production", false),
                opt(WaOtpSettings.OPT_RELAY_URL, "https://host:port/otp/v1/challenges", false),
                opt(WaOtpSettings.OPT_RELAY_CA_FILE, "Berkas PEM CA yang menerbitkan sertifikat relay", false),
                opt(WaOtpSettings.OPT_RELAY_TOKEN, "Token pembawa relay (minimal 32 karakter)", true),
                opt(WaOtpSettings.OPT_MAC_KEY_ID, "ID kunci K_host aktif", false),
                opt(WaOtpSettings.OPT_MAC_KEY, "K_host aktif, base64 32 byte", true),
                opt(WaOtpSettings.OPT_MAC_KEY_PREVIOUS_ID, "ID kunci K_host sebelumnya (hanya selama rotasi)", false),
                opt(WaOtpSettings.OPT_MAC_KEY_PREVIOUS, "K_host sebelumnya, base64 32 byte (hanya selama rotasi)", true));
    }

    private static ProviderConfigProperty opt(String name, String help, boolean secret) {
        return new ProviderConfigProperty(name, name, help, ProviderConfigProperty.STRING_TYPE, null, secret);
    }
}
