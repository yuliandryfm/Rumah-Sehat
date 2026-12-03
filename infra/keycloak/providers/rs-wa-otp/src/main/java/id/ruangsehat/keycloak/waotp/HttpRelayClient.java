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
        body.put("realm", OtpEngine.RELAY_REALM);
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
