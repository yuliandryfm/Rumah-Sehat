package id.ruangsehat.keycloak.waotp;

/**
 * Tujuan tantangan pada kontrak relay (ADR-032 butir 3). {@code login} dan {@code reset} milik rs-wa-otp-form (nomor
 * terverifikasi); {@code enroll} hanya milik rs-wa-enroll (nomor yang sedang didaftarkan, A32-T5). {@code change}
 * tidak ada selama "Ubah nomor WhatsApp" dimatikan (TD-157).
 */
enum Purpose {
    LOGIN("login"),
    RESET("reset"),
    ENROLL("enroll");

    private final String wire;

    Purpose(String wire) {
        this.wire = wire;
    }

    String wire() {
        return wire;
    }

    /** Nilai kontrak, atau null bila tidak dikenal. */
    static Purpose parse(String wire) {
        for (Purpose p : values()) {
            if (p.wire.equals(wire)) {
                return p;
            }
        }
        return null;
    }
}
