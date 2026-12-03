package id.ruangsehat.keycloak.waotp;

import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.events.EventBuilder;
import org.keycloak.models.UserModel;

/**
 * Pencatat event galat autentikator. Di Keycloak selalu {@link #KEYCLOAK} ({@code EventBuilder} alur); antarmuka ini
 * hanya agar kelas autentikator dapat diuji unit tanpa {@code EventBuilder}, yang butuh pustaka log server. Detail hanya
 * kelas alasan, tidak pernah kode, nomor, atau nilai rahasia.
 */
interface AuthEvents {
    /** Galat pada event alur ({@code ctx.getEvent()}); {@code detailKey} null = tanpa detail. */
    void error(AuthenticationFlowContext ctx, UserModel user, String detailKey, String detailValue, String error);

    /** Membuang detail dari event alur ({@code EventBuilder.removeDetail}). */
    void removeDetail(AuthenticationFlowContext ctx, String key);

    /** Galat pada salinan event alur, sehingga event alur sendiri tidak berubah. */
    void errorCopy(AuthenticationFlowContext ctx, UserModel user, String detailKey, String detailValue, String error);

    AuthEvents KEYCLOAK = new AuthEvents() {
        @Override
        public void error(AuthenticationFlowContext ctx, UserModel user, String detailKey, String detailValue, String error) {
            emit(ctx.getEvent(), user, detailKey, detailValue, error);
        }

        @Override
        public void removeDetail(AuthenticationFlowContext ctx, String key) {
            ctx.getEvent().removeDetail(key);
        }

        @Override
        public void errorCopy(AuthenticationFlowContext ctx, UserModel user, String detailKey, String detailValue,
                String error) {
            emit(ctx.getEvent().clone(), user, detailKey, detailValue, error);
        }

        private void emit(EventBuilder e, UserModel user, String detailKey, String detailValue, String error) {
            e.user(user);
            if (detailKey != null) {
                e.detail(detailKey, detailValue);
            }
            e.error(error);
        }
    };
}
