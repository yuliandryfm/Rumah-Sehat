package id.ruangsehat.keycloak.waotp;

import com.fasterxml.jackson.databind.JsonNode;
import java.io.IOException;
import java.io.InputStream;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.net.http.HttpTimeoutException;
import java.nio.ByteBuffer;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.cert.Certificate;
import java.security.cert.CertificateFactory;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionStage;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.Flow;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLParameters;
import javax.net.ssl.TrustManagerFactory;
import org.keycloak.util.JsonSerialization;

/**
 * Klien relay dengan {@code java.net.http} (KEPUTUSAN-794): hanya memercayai CA dari {@code relay-ca-file}, verifikasi
 * nama host bawaan JDK, TLSv1.3, tanpa proxy dan pengalihan, satu batas waktu dari sambung sampai badan jawaban, badan
 * jawaban maksimal {@value #MAX_BODY} byte. Galat apa pun menjadi {@link RelayClient.Failed} dengan alasan tanpa nilai.
 */
final class HttpRelayClient implements RelayClient {
    static final int MAX_BODY = 2048;
    static final Set<String> ISSUED_FIELDS =
            Set.of("challenge_id", "salt", "mac", "key_id", "expires_in_s", "sender_mode", "recipient_hint");

    private final HttpClient http;
    private final URI uri;
    private final String bearer;
    private final Duration timeout;

    private HttpRelayClient(HttpClient http, URI uri, String bearer, Duration timeout) {
        this.http = http;
        this.uri = uri;
        this.bearer = bearer;
        this.timeout = timeout;
    }

    /** Klien dari konfigurasi; melempar bila berkas CA tidak dapat dibaca atau tidak memuat sertifikat. */
    static HttpRelayClient create(WaOtpSettings s, Duration timeout) throws IOException, GeneralSecurityException {
        SSLContext tls = sslContext(s.relayCaFile());
        SSLParameters params = new SSLParameters();
        params.setProtocols(new String[] {"TLSv1.3"});
        HttpClient http = HttpClient.newBuilder()
                .sslContext(tls)
                .sslParameters(params)
                .version(HttpClient.Version.HTTP_1_1)
                .followRedirects(HttpClient.Redirect.NEVER)
                .proxy(HttpClient.Builder.NO_PROXY)
                .connectTimeout(timeout)
                .build();
        return new HttpRelayClient(http, s.relayUri(), s.relayToken(), timeout);
    }

    /** SSLContext yang hanya memercayai sertifikat X.509 (PEM) di {@code caFile}. */
    static SSLContext sslContext(Path caFile) throws IOException, GeneralSecurityException {
        Collection<? extends Certificate> certs;
        try (InputStream in = Files.newInputStream(caFile)) {
            certs = CertificateFactory.getInstance("X.509").generateCertificates(in);
        }
        if (certs.isEmpty()) {
            throw new GeneralSecurityException("berkas CA relay tanpa sertifikat");
        }
        KeyStore ks = KeyStore.getInstance(KeyStore.getDefaultType());
        ks.load(null, null);
        int n = 0;
        for (Certificate c : certs) {
            ks.setCertificateEntry("relay-ca-" + n++, c);
        }
        TrustManagerFactory tmf = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
        tmf.init(ks);
        SSLContext ctx = SSLContext.getInstance("TLSv1.3");
        ctx.init(null, tmf.getTrustManagers(), null);
        return ctx;
    }

    @Override
    public Response create(String idempotencyKey, Request r) {
        Map<String, String> body = new LinkedHashMap<>();
        body.put("realm", r.realm());
        body.put("account_ref", r.accountRef());
        body.put("recipient", r.recipient());
        body.put("purpose", r.purpose().wire());
        body.put("locale", OtpPolicy.LOCALE);
        HttpRequest req;
        try {
            req = HttpRequest.newBuilder(uri)
                    .timeout(timeout)
                    .header("Authorization", "Bearer " + bearer)
                    .header("Idempotency-Key", idempotencyKey)
                    .header("Content-Type", "application/json")
                    .POST(HttpRequest.BodyPublishers.ofString(JsonSerialization.writeValueAsString(body)))
                    .build();
        } catch (IOException | IllegalArgumentException e) {
            return new Failed("request");
        }
        HttpResponse<byte[]> res;
        CompletableFuture<HttpResponse<byte[]>> pending = http.sendAsync(req, info -> new Limited(MAX_BODY));
        try {
            res = pending.get(timeout.toMillis(), TimeUnit.MILLISECONDS);
        } catch (TimeoutException e) {
            pending.cancel(true);
            return new Failed("timeout");
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return new Failed("interrupted");
        } catch (ExecutionException e) {
            // Batas waktu permintaan (HttpRequest.timeout) dapat lebih dulu dari pending.get: tetap kelas "timeout".
            if (e.getCause() instanceof HttpTimeoutException) {
                return new Failed("timeout");
            }
            return new Failed(e.getCause() instanceof TooLarge ? "body_too_large" : tls(e) ? "tls" : "transport");
        }
        return parse(res.statusCode(), res.headers().firstValue("content-type"), res.body());
    }

    /** Jawaban HTTP mentah atau kelas galat (tanpa nilai). */
    private record Raw(int status, Optional<String> contentType, byte[] body, String failure) {}

    /** POST JSON ke {@code path} relatif terhadap {@code relay-url} (ADR-037: rute reverse di bawah /otp/v1/). */
    private Raw post(String path, Map<String, String> body) {
        HttpRequest req;
        try {
            req = HttpRequest.newBuilder(uri.resolve(path))
                    .timeout(timeout)
                    .header("Authorization", "Bearer " + bearer)
                    .header("Content-Type", "application/json")
                    .POST(HttpRequest.BodyPublishers.ofString(JsonSerialization.writeValueAsString(body)))
                    .build();
        } catch (IOException | IllegalArgumentException e) {
            return new Raw(0, Optional.empty(), null, "request");
        }
        CompletableFuture<HttpResponse<byte[]>> pending = http.sendAsync(req, info -> new Limited(MAX_BODY));
        try {
            HttpResponse<byte[]> res = pending.get(timeout.toMillis(), TimeUnit.MILLISECONDS);
            return new Raw(res.statusCode(), res.headers().firstValue("content-type"), res.body(), null);
        } catch (TimeoutException e) {
            pending.cancel(true);
            return new Raw(0, Optional.empty(), null, "timeout");
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return new Raw(0, Optional.empty(), null, "interrupted");
        } catch (ExecutionException e) {
            if (e.getCause() instanceof HttpTimeoutException) {
                return new Raw(0, Optional.empty(), null, "timeout");
            }
            return new Raw(0, Optional.empty(), null,
                    e.getCause() instanceof TooLarge ? "body_too_large" : tls(e) ? "tls" : "transport");
        }
    }

    static final String REVERSE_PATH = "reverse-challenges";
    static final String STATUS_PATH = "reverse-challenges/status";
    static final String SIMULATOR_PATH = "simulator/inbound-messages";
    static final Set<String> REVERSE_FIELDS = Set.of("challenge_id", "token", "salt", "key_id", "expires_in_s",
            "sender_hint", "inbound_mode");

    @Override
    public ReverseResponse createReverse(ReverseRequest r) {
        Map<String, String> body = new LinkedHashMap<>();
        body.put("realm", r.realm());
        body.put("account_ref", r.accountRef());
        body.put("expected_sender", r.expectedSender());
        body.put("purpose", r.purpose().wire());
        body.put("binding_sha256", r.bindingSha256());
        Raw raw = post(REVERSE_PATH, body);
        return raw.failure() != null ? new Failed(raw.failure())
                : parseReverse(raw.status(), raw.contentType(), raw.body());
    }

    @Override
    public StatusResponse status(String challengeId, String binding) {
        Map<String, String> body = new LinkedHashMap<>();
        body.put("challenge_id", challengeId);
        body.put("binding", binding);
        Raw raw = post(STATUS_PATH, body);
        return raw.failure() != null ? new Failed(raw.failure())
                : parseStatus(raw.status(), raw.contentType(), raw.body());
    }

    @Override
    public boolean simulate(String sender, String text) {
        Map<String, String> body = new LinkedHashMap<>();
        body.put("sender", sender);
        body.put("text", text);
        Raw raw = post(SIMULATOR_PATH, body);
        return raw.failure() == null && raw.status() == 202;
    }

    private static JsonNode json(Optional<String> contentType, byte[] body) {
        if (contentType.isEmpty() || !contentType.get().toLowerCase(java.util.Locale.ROOT).startsWith("application/json")) {
            return null;
        }
        try {
            JsonNode n = JsonSerialization.mapper.readTree(body);
            return n != null && n.isObject() ? n : null;
        } catch (IOException e) {
            return null;
        }
    }

    /** Jawaban pembuatan tantangan reverse (ADR-037); apa pun di luar kontrak = Failed. */
    static ReverseResponse parseReverse(int status, Optional<String> contentType, byte[] body) {
        if (status != 201 && status != 422 && status != 429) {
            return new Failed(status == 401 ? "unauthorized" : "status");
        }
        JsonNode n = json(contentType, body);
        if (n == null) {
            return new Failed("json");
        }
        if (status == 422) {
            return "rejected".equals(text(n, "error")) ? new Rejected() : new Failed("json");
        }
        if (status == 429) {
            return "rate_limited".equals(text(n, "error")) ? new RateLimited() : new Failed("json");
        }
        List<String> names = new ArrayList<>();
        n.fieldNames().forEachRemaining(names::add);
        JsonNode exp = n.get("expires_in_s");
        if (names.size() != REVERSE_FIELDS.size() || !REVERSE_FIELDS.containsAll(names) || !exp.isIntegralNumber()
                || !exp.canConvertToLong()) {
            return new Failed("json");
        }
        String id = text(n, "challenge_id");
        String token = text(n, "token");
        String keyId = text(n, "key_id");
        String hint = text(n, "sender_hint");
        String mode = text(n, "inbound_mode");
        byte[] salt = base64(text(n, "salt"));
        if (id == null || token == null || keyId == null || hint == null || mode == null || salt == null) {
            return new Failed("json");
        }
        return new ReverseIssued(id, token, salt, keyId, exp.asLong(), hint, mode);
    }

    /** Jawaban status (ADR-037 butir 4); apa pun di luar kontrak = Failed. */
    static StatusResponse parseStatus(int status, Optional<String> contentType, byte[] body) {
        if (status != 200) {
            return new Failed(status == 401 ? "unauthorized" : "status");
        }
        JsonNode n = json(contentType, body);
        if (n == null) {
            return new Failed("json");
        }
        String state = text(n, "state");
        if ("pending".equals(state)) {
            return new Pending();
        }
        if ("closed".equals(state)) {
            String reason = text(n, "reason");
            return reason == null ? new Failed("json") : new Closed(reason);
        }
        if ("verified".equals(state)) {
            byte[] proof = base64(text(n, "proof"));
            String keyId = text(n, "key_id");
            return proof == null || keyId == null ? new Failed("json") : new Verified(proof, keyId);
        }
        return new Failed("json");
    }

    /** Galat jabat tangan TLS (CA, nama host, protokol), dibedakan dari galat sambung untuk test dan diagnosis. */
    private static boolean tls(Throwable e) {
        for (Throwable c = e; c != null; c = c.getCause()) {
            if (c instanceof javax.net.ssl.SSLException) {
                return true;
            }
        }
        return false;
    }

    /** {@code HttpClient} JDK 21 dapat ditutup; dipanggil lewat close() factory. */
    @Override
    public void close() {
        http.close();
    }

    /** Jawaban relay menurut kontrak ADR-032 butir 3; apa pun di luar kontrak = Failed. */
    static Response parse(int status, Optional<String> contentType, byte[] body) {
        if (status == 401) {
            return new Failed("unauthorized");
        }
        if (status != 201 && status != 422 && status != 429) {
            return new Failed("status");
        }
        if (contentType.isEmpty() || !contentType.get().toLowerCase(java.util.Locale.ROOT).startsWith("application/json")) {
            return new Failed("content_type");
        }
        JsonNode n;
        try {
            n = JsonSerialization.mapper.readTree(body);
        } catch (IOException e) {
            return new Failed("json");
        }
        if (n == null || !n.isObject()) {
            return new Failed("json");
        }
        if (status == 422) {
            return "rejected".equals(text(n, "error")) ? new Rejected() : new Failed("json");
        }
        if (status == 429) {
            JsonNode s = n.get("retry_after_s");
            return "rate_limited".equals(text(n, "error")) && s != null && s.canConvertToLong() && s.isIntegralNumber()
                    ? new RateLimited() : new Failed("json");
        }
        List<String> names = new ArrayList<>();
        n.fieldNames().forEachRemaining(names::add);
        if (names.size() != ISSUED_FIELDS.size() || !ISSUED_FIELDS.containsAll(names)) {
            return new Failed("json");
        }
        JsonNode exp = n.get("expires_in_s");
        if (!exp.isIntegralNumber() || !exp.canConvertToLong()) {
            return new Failed("json");
        }
        String challengeId = text(n, "challenge_id");
        String keyId = text(n, "key_id");
        String mode = text(n, "sender_mode");
        String hint = text(n, "recipient_hint");
        byte[] salt = base64(text(n, "salt"));
        byte[] mac = base64(text(n, "mac"));
        if (challengeId == null || keyId == null || mode == null || hint == null || salt == null || mac == null) {
            return new Failed("json");
        }
        return new Issued(challengeId, salt, mac, keyId, exp.asLong(), mode, hint);
    }

    private static String text(JsonNode n, String field) {
        JsonNode v = n.get(field);
        return v != null && v.isTextual() ? v.asText() : null;
    }

    private static byte[] base64(String s) {
        if (s == null) {
            return null;
        }
        try {
            return Base64.getDecoder().decode(s);
        } catch (IllegalArgumentException e) {
            return null;
        }
    }

    /** Galat badan jawaban melebihi batas. */
    static final class TooLarge extends IOException {
        private static final long serialVersionUID = 1L;

        TooLarge() {
            super("badan jawaban relay melebihi batas");
        }
    }

    /** Pengumpul badan jawaban yang membatalkan langganan begitu melewati batas. */
    static final class Limited implements HttpResponse.BodySubscriber<byte[]> {
        private final int max;
        private final CompletableFuture<byte[]> result = new CompletableFuture<>();
        private final ByteBuffer buf;
        private Flow.Subscription subscription;

        Limited(int max) {
            this.max = max;
            this.buf = ByteBuffer.allocate(max);
        }

        @Override
        public CompletionStage<byte[]> getBody() {
            return result;
        }

        @Override
        public void onSubscribe(Flow.Subscription s) {
            subscription = s;
            s.request(Long.MAX_VALUE);
        }

        @Override
        public void onNext(List<ByteBuffer> items) {
            if (result.isDone()) {
                return;
            }
            for (ByteBuffer b : items) {
                if (b.remaining() > buf.remaining()) {
                    subscription.cancel();
                    result.completeExceptionally(new TooLarge());
                    return;
                }
                buf.put(b);
            }
        }

        @Override
        public void onError(Throwable t) {
            result.completeExceptionally(t);
        }

        @Override
        public void onComplete() {
            if (result.isDone()) {
                return;
            }
            byte[] out = new byte[buf.position()];
            buf.flip().get(out);
            result.complete(out);
        }
    }
}
