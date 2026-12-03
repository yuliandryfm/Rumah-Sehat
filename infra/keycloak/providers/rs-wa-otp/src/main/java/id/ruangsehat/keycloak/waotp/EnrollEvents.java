package id.ruangsehat.keycloak.waotp;

import org.keycloak.authentication.RequiredActionContext;
import org.keycloak.events.Details;
import org.keycloak.events.EventBuilder;
import org.keycloak.events.EventType;
import org.keycloak.models.UserModel;

/**
 * Pencatat event rs-wa-enroll. Di Keycloak selalu {@link #KEYCLOAK} (salinan {@code EventBuilder} konteks required
 * action, sehingga event konteks sendiri tidak berubah); antarmuka ini agar kelas required action dapat diuji unit tanpa
 * {@code EventBuilder}. Detail hanya kelas: mode, langkah, alasan. Tidak pernah kode, nomor, atau password.
 */
interface EnrollEvents {
    /** Detail mode/langkah rs-wa-enroll (nilai: {@code activation}, {@code recovery}, {@code blocked}, ...). */
    String DETAIL_ENROLL = "rs_wa_enroll";
    /** Jenis kredensial pada event {@code UPDATE_CREDENTIAL} pengikatan nomor (E-04, dipetakan backend). */
    String CREDENTIAL_TYPE = "rs-wa-phone";

    /** Galat (event konteks, {@code CUSTOM_REQUIRED_ACTION_ERROR}) dengan detail kelas alasan. */
    void error(RequiredActionContext ctx, UserModel user, String detail, String error);

    /** Nomor terikat: event {@code UPDATE_CREDENTIAL} sukses dengan {@code credential_type=rs-wa-phone} dan mode. */
    void bound(RequiredActionContext ctx, UserModel user, String mode);

    EnrollEvents KEYCLOAK = new EnrollEvents() {
        @Override
        public void error(RequiredActionContext ctx, UserModel user, String detail, String error) {
            EventBuilder e = ctx.getEvent().clone();
            e.user(user);
            e.detail(Details.CUSTOM_REQUIRED_ACTION, RsWaEnrollActionFactory.ID);
            e.detail(DETAIL_ENROLL, detail);
            e.error(error);
        }

        @Override
        public void bound(RequiredActionContext ctx, UserModel user, String mode) {
            EventBuilder e = ctx.getEvent().clone();
            e.event(EventType.UPDATE_CREDENTIAL);
            e.user(user);
            e.detail(Details.CREDENTIAL_TYPE, CREDENTIAL_TYPE);
            e.detail(Details.CUSTOM_REQUIRED_ACTION, RsWaEnrollActionFactory.ID);
            e.detail(DETAIL_ENROLL, mode);
            e.success();
        }
    };
}
