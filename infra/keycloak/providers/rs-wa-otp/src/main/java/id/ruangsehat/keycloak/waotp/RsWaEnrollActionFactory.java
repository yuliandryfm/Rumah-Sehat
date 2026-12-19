package id.ruangsehat.keycloak.waotp;

import java.security.SecureRandom;
import java.util.List;
import org.keycloak.Config;
import org.keycloak.authentication.Authenticator;
import org.keycloak.authentication.RequiredActionFactory;
import org.keycloak.authentication.RequiredActionProvider;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.KeycloakSessionFactory;
import org.keycloak.provider.ProviderConfigProperty;
import org.keycloak.provider.ProviderFactory;

/**
 * Factory required action {@code rs-wa-enroll} (ADR-032 butir 6, A32-T5). Tanpa konfigurasi sendiri: memakai mesin OTP
 * factory {@code rs-wa-otp-form} (opsi SPI KEPUTUSAN-793 dibaca sekali, satu klien relay, satu set kunci MAC;
 * KEPUTUSAN-798). Bila factory itu tidak ada, setiap pengiriman kode gagal-tertutup ({@code CONFIG_INVALID}).
 *
 * <p>{@link #isOneTimeAction} true: token aksi yang memuat aksi ini tidak dapat dipakai lagi sesudah alurnya selesai.
 * "Ubah nomor WhatsApp" lewat {@code kc_action} tidak didukung ({@code initiatedActionSupport} bawaan NOT_SUPPORTED,
 * TD-157). NOT_SUPPORTED saja tidak menolak permintaan ber-{@code kc_action=rs-wa-enroll}: Keycloak melewati aksi lalu
 * menerbitkan kode otorisasi. Penolakannya ada di {@link RsWaEnrollAction#dropKcAction} (KEPUTUSAN-802, koreksi
 * KEPUTUSAN-799).
 */
public final class RsWaEnrollActionFactory implements RequiredActionFactory {
    public static final String ID = "rs-wa-enroll";

    @Override
    public RequiredActionProvider create(KeycloakSession session) {
        KeycloakSessionFactory f = session.getKeycloakSessionFactory();
        return new RsWaEnrollAction(engine(f), reverse(f), EnrollNotifier.KEYCLOAK, EnrollEvents.KEYCLOAK);
    }

    /** Mesin OTP rs-wa-otp-form, atau mesin tanpa konfigurasi (gagal-tertutup) bila tidak tersedia. */
    static OtpEngine engine(KeycloakSessionFactory factory) {
        RsWaOtpFormAuthenticatorFactory otp = otpFactory(factory);
        OtpEngine e = otp != null ? otp.engine() : null;
        return e != null ? e : unavailable();
    }

    /**
     * Mesin reverse OTP rs-wa-otp-form (ADR-037, TD-771), atau null bila factory itu tidak ada (pendaftaran nomor lalu
     * memakai mesin keluar, yang gagal-tertutup tanpa konfigurasi). Mode diikuti dari opsi {@code factor-mode} yang
     * sama dengan login, sehingga login dan pendaftaran nomor tidak pernah memakai arah yang berbeda.
     */
    static ReverseEngine reverse(KeycloakSessionFactory factory) {
        RsWaOtpFormAuthenticatorFactory otp = otpFactory(factory);
        return otp != null ? otp.reverse() : null;
    }

    private static RsWaOtpFormAuthenticatorFactory otpFactory(KeycloakSessionFactory factory) {
        ProviderFactory<?> f = factory == null ? null
                : factory.getProviderFactory(Authenticator.class, RsWaOtpFormAuthenticatorFactory.ID);
        return f instanceof RsWaOtpFormAuthenticatorFactory otp ? otp : null;
    }

    static OtpEngine unavailable() {
        return new OtpEngine(new WaOtpSettings.Invalid(DeployEnv.PRODUCTION, RsWaOtpFormAuthenticatorFactory.ID),
                (key, req) -> new RelayClient.Failed("config"), new SecureRandom());
    }

    @Override
    public void init(Config.Scope config) {}

    @Override
    public void postInit(KeycloakSessionFactory factory) {}

    @Override
    public void close() {}

    @Override
    public String getId() {
        return ID;
    }

    @Override
    public String getDisplayText() {
        return "Daftarkan nomor WhatsApp (rs-wa-enroll)";
    }

    /** Ditulis eksplisit agar perubahan bawaan Keycloak tidak melonggarkannya. */
    @Override
    public boolean isOneTimeAction() {
        return true;
    }

    /**
     * Tanpa konfigurasi: tidak ada {@code max_auth_age} sendiri, jadi berlaku bawaan Keycloak (300 detik) untuk
     * autentikasi ulang permintaan ber-{@code kc_action}. Konfigurasi ini tidak mencegah {@code kc_action}; lihat
     * {@link RsWaEnrollAction#dropKcAction}.
     */
    @Override
    public List<ProviderConfigProperty> getConfigMetadata() {
        return List.of();
    }
}
