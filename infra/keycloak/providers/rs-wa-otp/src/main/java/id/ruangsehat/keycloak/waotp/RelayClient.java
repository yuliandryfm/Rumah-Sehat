package id.ruangsehat.keycloak.waotp;

/** Panggilan Keycloak ke {@code POST /otp/v1/challenges} relay (ADR-032 butir 3). */
interface RelayClient extends AutoCloseable {
    /** Permintaan; nomor hanya hidup di objek ini dan badan HTTP, tidak pernah dicatat. */
    record Request(String realm, String accountRef, String recipient, Purpose purpose) {
        @Override
        public String toString() {
            return "Request[purpose=" + purpose + "]";
        }
    }

    /** Jawaban relay yang sudah diurai; isi Issued belum divalidasi terhadap konfigurasi (itu tugas OtpEngine). */
    sealed interface Response permits Issued, RateLimited, Rejected, Failed {}

    /** 201. */
    record Issued(String challengeId, byte[] salt, byte[] mac, String keyId, long expiresInS, String senderMode,
            String recipientHint) implements Response {
        public Issued {
            salt = salt.clone();
            mac = mac.clone();
        }

        @Override
        public byte[] salt() {
            return salt.clone();
        }

        @Override
        public byte[] mac() {
            return mac.clone();
        }

        @Override
        public String toString() {
            return "Issued[keyId=" + keyId + ", expiresInS=" + expiresInS + ", senderMode=" + senderMode + "]";
        }

        @Override
        public boolean equals(Object o) {
            return this == o;
        }

        @Override
        public int hashCode() {
            return System.identityHashCode(this);
        }
    }

    /** 429; {@code retry_after_s} diperiksa bentuknya tetapi tidak dipakai (pesan "belum terkirim", jeda penuh). */
    record RateLimited() implements Response {}

    /** 422: isi ditolak atau nomor ditolak permanen. */
    record Rejected() implements Response {}

    /** Galat jaringan, TLS, waktu habis, 401, 5xx, atau jawaban salah bentuk; {@code reason} tanpa nilai rahasia. */
    record Failed(String reason) implements Response {}

    Response create(String idempotencyKey, Request request);

    /** Melepas sumber daya klien; bawaan tanpa sumber daya. */
    @Override
    default void close() {}
}
