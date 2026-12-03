package id.ruangsehat.keycloak.waotp;

/** Tujuan tantangan pada kontrak relay (ADR-032 butir 3). {@code enroll} milik rs-wa-enroll (A32-T5). */
enum Purpose {
    LOGIN("login"),
    RESET("reset");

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
