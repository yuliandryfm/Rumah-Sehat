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
    record RateLimited() implements Response, ReverseResponse {}

    /** 422: isi ditolak atau nomor ditolak permanen. */
    record Rejected() implements Response, ReverseResponse {}

    /** Galat jaringan, TLS, waktu habis, 401, 5xx, atau jawaban salah bentuk; {@code reason} tanpa nilai rahasia. */
    record Failed(String reason) implements Response, ReverseResponse, StatusResponse {}

    Response create(String idempotencyKey, Request request);

    /**
     * Permintaan tantangan reverse (ADR-037, {@code POST /otp/v1/reverse-challenges}); nomor yang wajib menjadi pengirim
     * hanya hidup di objek ini dan badan HTTP.
     */
    record ReverseRequest(String realm, String accountRef, String expectedSender, Purpose purpose,
            String bindingSha256) {
        @Override
        public String toString() {
            return "ReverseRequest[purpose=" + purpose + "]";
        }
    }

    sealed interface ReverseResponse permits ReverseIssued, RateLimited, Rejected, Failed {}

    /** 201 reverse. Token hanya untuk tautan {@code wa.me}; tidak pernah dicatat. */
    record ReverseIssued(String challengeId, String token, byte[] salt, String keyId, long expiresInS, String senderHint,
            String inboundMode) implements ReverseResponse {
        public ReverseIssued {
            salt = salt.clone();
        }

        @Override
        public byte[] salt() {
            return salt.clone();
        }

        @Override
        public String toString() {
            return "ReverseIssued[keyId=" + keyId + ", expiresInS=" + expiresInS + ", inboundMode=" + inboundMode + "]";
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

    /** Jawaban {@code POST /otp/v1/reverse-challenges/status}. */
    sealed interface StatusResponse permits Pending, Verified, Closed, Failed {}

    record Pending() implements StatusResponse {}

    /** Terverifikasi: bukti MAC atas tantangan dengan awalan {@code rv1:} (ADR-037 butir 4). */
    record Verified(byte[] proof, String keyId) implements StatusResponse {
        public Verified {
            proof = proof.clone();
        }

        @Override
        public byte[] proof() {
            return proof.clone();
        }

        @Override
        public String toString() {
            return "Verified[keyId=" + keyId + "]";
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

    /** Ditutup; {@code reason} kelas internal relay (hanya untuk event, tidak ke layar). */
    record Closed(String reason) implements StatusResponse {}

    /** Bawaan: mode reverse tidak didukung klien ini (gagal-tertutup). */
    default ReverseResponse createReverse(ReverseRequest request) {
        return new Failed("unsupported");
    }

    /** Bawaan: tidak didukung (gagal-tertutup). */
    default StatusResponse status(String challengeId, String binding) {
        return new Failed("unsupported");
    }

    /** Kiriman simulator demo; true bila relay menerima (202). Bawaan: tidak didukung. */
    default boolean simulate(String sender, String text) {
        return false;
    }

    /** Melepas sumber daya klien; bawaan tanpa sumber daya. */
    @Override
    default void close() {}
}
