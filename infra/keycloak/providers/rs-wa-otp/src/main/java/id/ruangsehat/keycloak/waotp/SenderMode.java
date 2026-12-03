package id.ruangsehat.keycloak.waotp;

/** {@code sender_mode} jawaban relay (ADR-032 butir 3). Nilai lain ditolak (gagal-tertutup). */
enum SenderMode {
    STATIC("static"),
    WHATSAPP("whatsapp");

    private final String wire;

    SenderMode(String wire) {
        this.wire = wire;
    }

    static SenderMode parse(String wire) {
        for (SenderMode m : values()) {
            if (m.wire.equals(wire)) {
                return m;
            }
        }
        return null;
    }
}
