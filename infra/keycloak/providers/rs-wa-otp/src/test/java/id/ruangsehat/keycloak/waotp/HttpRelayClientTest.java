package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.fasterxml.jackson.databind.JsonNode;
import com.sun.net.httpserver.HttpExchange;
import com.sun.net.httpserver.HttpsConfigurator;
import com.sun.net.httpserver.HttpsParameters;
import com.sun.net.httpserver.HttpsServer;
import java.io.IOException;
import java.io.InputStream;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.KeyStore;
import java.security.cert.CertificateException;
import java.time.Duration;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;
import javax.net.ssl.KeyManagerFactory;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLHandshakeException;
import javax.net.ssl.SSLParameters;
import javax.net.ssl.SSLSocket;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeAll;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;
import org.keycloak.util.JsonSerialization;

/** Klien relay terhadap server HTTPS JDK dengan CA uji sekali pakai (keytool), KEPUTUSAN-794. */
class HttpRelayClientTest {
    private static final String PW = "uji-pw-sekali";
    private static final String ISSUED = "{\"challenge_id\":\"0193b7a2-5c1e-7d4f-8a90-1b2c3d4e5f60\",\"salt\":\"AAAAAAAAAAAAAAAAAAAAAA==\","
            + "\"mac\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\",\"key_id\":\"k1\",\"expires_in_s\":300,"
            + "\"sender_mode\":\"static\",\"recipient_hint\":\"7890\"}";

    @TempDir
    static Path dir;

    private HttpsServer server;
    /** Dilepas di {@link #stop()}: handler lambat menunggu ini, bukan tidur dengan durasi tetap. */
    private final CountDownLatch release = new CountDownLatch(1);
    private final List<Map<String, Object>> seen = new ArrayList<>();

    @BeforeAll
    static void pki() throws Exception {
        keytool("-genkeypair", "-alias", "ca", "-keyalg", "EC", "-groupname", "secp256r1", "-dname", "CN=rs-uji-ca",
                "-ext", "bc:c", "-validity", "2", "-keystore", ks("ca"));
        keytool("-exportcert", "-rfc", "-alias", "ca", "-file", dir.resolve("ca.pem").toString(), "-keystore", ks("ca"));
        keytool("-genkeypair", "-alias", "lain", "-keyalg", "EC", "-groupname", "secp256r1", "-dname", "CN=rs-uji-lain",
                "-ext", "bc:c", "-validity", "2", "-keystore", ks("lain"));
        keytool("-exportcert", "-rfc", "-alias", "lain", "-file", dir.resolve("lain.pem").toString(), "-keystore", ks("lain"));
        keytool("-genkeypair", "-alias", "srv", "-keyalg", "EC", "-groupname", "secp256r1", "-dname", "CN=127.0.0.1",
                "-validity", "2", "-keystore", ks("srv"));
        keytool("-certreq", "-alias", "srv", "-file", dir.resolve("srv.csr").toString(), "-keystore", ks("srv"));
        // Hanya IP 127.0.0.1 di SAN: nama "localhost" wajib ditolak verifikasi nama host.
        keytool("-gencert", "-alias", "ca", "-infile", dir.resolve("srv.csr").toString(), "-outfile",
                dir.resolve("srv.pem").toString(), "-rfc", "-ext", "san=ip:127.0.0.1", "-validity", "2", "-keystore", ks("ca"));
        keytool("-importcert", "-noprompt", "-alias", "ca", "-file", dir.resolve("ca.pem").toString(), "-keystore", ks("srv"));
        keytool("-importcert", "-alias", "srv", "-file", dir.resolve("srv.pem").toString(), "-keystore", ks("srv"));
        // F4: CA, kunci, dan masa berlaku sama dengan srv; hanya SAN berbeda (DNS:lain.invalid, tanpa IP 127.0.0.1).
        keytool("-genkeypair", "-alias", "srvlain", "-keyalg", "EC", "-groupname", "secp256r1", "-dname", "CN=lain.invalid",
                "-validity", "2", "-keystore", ks("srvlain"));
        keytool("-certreq", "-alias", "srvlain", "-file", dir.resolve("srvlain.csr").toString(), "-keystore", ks("srvlain"));
        keytool("-gencert", "-alias", "ca", "-infile", dir.resolve("srvlain.csr").toString(), "-outfile",
                dir.resolve("srvlain.pem").toString(), "-rfc", "-ext", "san=dns:lain.invalid", "-validity", "2", "-keystore", ks("ca"));
        keytool("-importcert", "-noprompt", "-alias", "ca", "-file", dir.resolve("ca.pem").toString(), "-keystore", ks("srvlain"));
        keytool("-importcert", "-alias", "srvlain", "-file", dir.resolve("srvlain.pem").toString(), "-keystore", ks("srvlain"));
    }

    private static String ks(String name) {
        return dir.resolve(name + ".p12").toString();
    }

    private static void keytool(String... args) throws IOException, InterruptedException {
        List<String> cmd = new ArrayList<>();
        cmd.add(Path.of(System.getProperty("java.home"), "bin", "keytool").toString());
        cmd.addAll(List.of(args));
        cmd.addAll(List.of("-storepass", PW, "-keypass", PW, "-storetype", "PKCS12"));
        Process p = new ProcessBuilder(cmd).redirectErrorStream(true).start();
        String out = new String(p.getInputStream().readAllBytes(), StandardCharsets.UTF_8);
        assertTrue(p.waitFor(60, TimeUnit.SECONDS) && p.exitValue() == 0, "keytool " + args[0] + ": " + out);
    }

    private int start(Consumer<HttpExchange> handler) throws Exception {
        return start(handler, "srv", null);
    }

    /** Server HTTPS uji dengan keystore {@code keystore}; {@code protocol} non-null membatasi protokol TLS server. */
    private int start(Consumer<HttpExchange> handler, String keystore, String protocol) throws Exception {
        KeyStore k = KeyStore.getInstance("PKCS12");
        try (InputStream in = Files.newInputStream(Path.of(ks(keystore)))) {
            k.load(in, PW.toCharArray());
        }
        KeyManagerFactory kmf = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
        kmf.init(k, PW.toCharArray());
        SSLContext ctx = SSLContext.getInstance("TLS");
        ctx.init(kmf.getKeyManagers(), null, null);
        server = HttpsServer.create(new InetSocketAddress("127.0.0.1", 0), 0);
        server.setHttpsConfigurator(new HttpsConfigurator(ctx) {
            @Override
            public void configure(HttpsParameters params) {
                SSLParameters p = ctx.getDefaultSSLParameters();
                if (protocol != null) {
                    p.setProtocols(new String[] {protocol});
                }
                params.setSSLParameters(p);
            }
        });
        server.createContext("/", ex -> {
            Map<String, Object> r = new HashMap<>();
            r.put("method", ex.getRequestMethod());
            r.put("path", ex.getRequestURI().toString());
            r.put("headers", ex.getRequestHeaders());
            r.put("body", new String(ex.getRequestBody().readAllBytes(), StandardCharsets.UTF_8));
            seen.add(r);
            handler.accept(ex);
            ex.close();
        });
        server.start();
        return server.getAddress().getPort();
    }

    @AfterEach
    void stop() {
        release.countDown();
        if (server != null) {
            server.stop(0);
        }
    }

    private static Consumer<HttpExchange> reply(int status, String contentType, String body) {
        return ex -> {
            try {
                if (contentType != null) {
                    ex.getResponseHeaders().add("Content-Type", contentType);
                }
                byte[] b = body.getBytes(StandardCharsets.UTF_8);
                ex.sendResponseHeaders(status, b.length == 0 ? -1 : b.length);
                if (b.length > 0) {
                    ex.getResponseBody().write(b);
                }
            } catch (IOException e) {
                throw new java.io.UncheckedIOException(e);
            }
        };
    }

    private HttpRelayClient client(String host, int port, String ca, Duration timeout) throws Exception {
        Map<String, String> o = new HashMap<>(Fixtures.options("local"));
        o.put("relay-url", "https://" + host + ":" + port + "/otp/v1/challenges");
        o.put("relay-ca-file", dir.resolve(ca).toString());
        WaOtpSettings s = assertInstanceOf(WaOtpSettings.Ok.class, WaOtpSettings.parse(o::get)).settings();
        return HttpRelayClient.create(s, timeout);
    }

    private RelayClient.Response call(HttpRelayClient c) {
        return c.create("a".repeat(64), new RelayClient.Request("korporat", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN));
    }

    @Test
    void issuedAndRequestFollowsContract() throws Exception {
        int port = start(reply(201, "application/json", ISSUED));
        RelayClient.Issued i = assertInstanceOf(RelayClient.Issued.class, call(client("127.0.0.1", port, "ca.pem", Duration.ofSeconds(5))));
        assertEquals("k1", i.keyId());
        assertEquals(300, i.expiresInS());
        assertArrayEquals(new byte[16], i.salt());
        Map<String, Object> r = seen.get(0);
        assertEquals("POST", r.get("method"));
        assertEquals("/otp/v1/challenges", r.get("path"));
        com.sun.net.httpserver.Headers h = (com.sun.net.httpserver.Headers) r.get("headers");
        assertEquals(List.of("Bearer " + Fixtures.TOKEN), h.get("Authorization"));
        assertEquals(List.of("a".repeat(64)), h.get("Idempotency-Key"));
        assertEquals(List.of("application/json"), h.get("Content-Type"));
        JsonNode body = JsonSerialization.mapper.readTree((String) r.get("body"));
        assertEquals(5, body.size());
        assertEquals("korporat", body.get("realm").asText());
        assertEquals(Fixtures.ACCOUNT, body.get("account_ref").asText());
        assertEquals(Fixtures.PHONE, body.get("recipient").asText());
        assertEquals("login", body.get("purpose").asText());
        assertEquals("id", body.get("locale").asText());
    }

    // trace: CR-048 B48-T2 (KEPUTUSAN-1340): realm subjek diteruskan apa adanya ke badan relay, bukan konstanta korporat
    @Test
    void requestCarriesSubjectRealm() throws Exception {
        int port = start(reply(201, "application/json", ISSUED));
        HttpRelayClient c = client("127.0.0.1", port, "ca.pem", Duration.ofSeconds(5));
        assertInstanceOf(RelayClient.Issued.class,
                c.create("b".repeat(64), new RelayClient.Request("pasien", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.ENROLL)));
        JsonNode body = JsonSerialization.mapper.readTree((String) seen.get(0).get("body"));
        assertEquals("pasien", body.get("realm").asText());
        assertEquals("enroll", body.get("purpose").asText());
    }

    @Test
    void untrustedCaRefused() throws Exception {
        int port = start(reply(201, "application/json", ISSUED));
        RelayClient.Failed f = assertInstanceOf(RelayClient.Failed.class, call(client("127.0.0.1", port, "lain.pem", Duration.ofSeconds(5))));
        assertEquals("tls", f.reason());
        assertTrue(seen.isEmpty(), "token tidak pernah terkirim ke server yang tidak tepercaya");
    }

    /**
     * F4 review keamanan 96090bc: sertifikat dari CA tepercaya yang sama, tetapi SAN hanya DNS:lain.invalid, di 127.0.0.1.
     * Klien gagal di jabat tangan TLS (bukan galat sambung), dan penyebabnya verifikasi nama host: jabat tangan dengan
     * SSLContext klien yang sama dan identifikasi endpoint HTTPS (yang dipasang HttpClient JDK) ditolak dengan
     * CertificateException nama host, sedangkan tanpa identifikasi endpoint berhasil.
     */
    @Test
    void hostnameMismatchRefused() throws Exception {
        int port = start(reply(201, "application/json", ISSUED), "srvlain", null);
        RelayClient.Failed f = assertInstanceOf(RelayClient.Failed.class, call(client("127.0.0.1", port, "ca.pem", Duration.ofSeconds(5))));
        assertEquals("tls", f.reason());
        assertTrue(seen.isEmpty(), "token tidak pernah terkirim ke server dengan nama host lain");
        SSLContext clientCtx = HttpRelayClient.sslContext(dir.resolve("ca.pem"));
        SSLHandshakeException e = assertThrows(SSLHandshakeException.class, () -> handshake(clientCtx, port, "HTTPS"));
        Throwable cause = e;
        while (cause != null && !(cause instanceof CertificateException)) {
            cause = cause.getCause();
        }
        assertInstanceOf(CertificateException.class, cause, "penyebab: sertifikat ditolak");
        assertTrue(String.valueOf(cause.getMessage()).contains("subject alternative names"), cause.getMessage());
        handshake(clientCtx, port, null);
    }

    private static void handshake(SSLContext ctx, int port, String endpointIdentification) throws IOException {
        try (SSLSocket s = (SSLSocket) ctx.getSocketFactory().createSocket("127.0.0.1", port)) {
            SSLParameters p = s.getSSLParameters();
            p.setEndpointIdentificationAlgorithm(endpointIdentification);
            p.setProtocols(new String[] {"TLSv1.3"});
            s.setSSLParameters(p);
            s.startHandshake();
        }
    }

    /** F4: server yang hanya menawarkan TLSv1.2 ditolak (klien hanya TLSv1.3), sebelum permintaan terkirim. */
    @Test
    void tls12OnlyServerRefused() throws Exception {
        int port = start(reply(201, "application/json", ISSUED), "srv", "TLSv1.2");
        RelayClient.Failed f = assertInstanceOf(RelayClient.Failed.class, call(client("127.0.0.1", port, "ca.pem", Duration.ofSeconds(5))));
        assertEquals("tls", f.reason());
        assertTrue(seen.isEmpty());
    }

    @Test
    void localhostNameNotInSanRefused() throws Exception {
        int port = start(reply(201, "application/json", ISSUED));
        assertInstanceOf(RelayClient.Failed.class, call(client("localhost", port, "ca.pem", Duration.ofSeconds(5))));
        assertTrue(seen.isEmpty());
    }

    /**
     * Relay tidak menjawab: gagal-tertutup dengan kelas "timeout", tanpa menunggu jawaban. Klien dibuat sebelum stopwatch
     * (memuat PEM dan SSLContext); handler menunggu latch yang dilepas sesudah test. Batas longgar: yang diuji adalah
     * tidak menunggu relay, bukan kecepatan mutlak (F7 review kode b791857).
     */
    @Test
    void timeoutFailsClosed() throws Exception {
        int port = start(ex -> {
            try {
                release.await(30, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            reply(201, "application/json", ISSUED).accept(ex);
        });
        HttpRelayClient c = client("127.0.0.1", port, "ca.pem", Duration.ofMillis(500));
        long t = System.nanoTime();
        RelayClient.Failed f = assertInstanceOf(RelayClient.Failed.class, call(c));
        long elapsed = System.nanoTime() - t;
        assertEquals("timeout", f.reason());
        assertTrue(elapsed < TimeUnit.SECONDS.toNanos(10), "klien menunggu relay: " + elapsed + " ns");
    }

    @Test
    void oversizedBodyRefused() throws Exception {
        int port = start(reply(201, "application/json", ISSUED + " ".repeat(HttpRelayClient.MAX_BODY)));
        assertEquals("body_too_large",
                assertInstanceOf(RelayClient.Failed.class, call(client("127.0.0.1", port, "ca.pem", Duration.ofSeconds(5)))).reason());
    }

    @Test
    void redirectNotFollowed() throws Exception {
        int port = start(ex -> {
            ex.getResponseHeaders().add("Location", "https://127.0.0.1:1/lain");
            reply(307, "application/json", "{}").accept(ex);
        });
        assertEquals("status",
                assertInstanceOf(RelayClient.Failed.class, call(client("127.0.0.1", port, "ca.pem", Duration.ofSeconds(5)))).reason());
        assertEquals(1, seen.size());
    }

    @Test
    void relayDownFailsClosed() throws Exception {
        int port = start(reply(201, "application/json", ISSUED));
        server.stop(0);
        server = null;
        assertEquals("transport",
                assertInstanceOf(RelayClient.Failed.class, call(client("127.0.0.1", port, "ca.pem", Duration.ofSeconds(2)))).reason());
    }

    @Test
    void caFileWithoutCertificateRejected() throws Exception {
        Path empty = dir.resolve("kosong.pem");
        Files.writeString(empty, "bukan sertifikat\n");
        Map<String, String> o = new HashMap<>(Fixtures.options("local"));
        o.put("relay-ca-file", empty.toString());
        WaOtpSettings s = assertInstanceOf(WaOtpSettings.Ok.class, WaOtpSettings.parse(o::get)).settings();
        assertThrows(java.security.GeneralSecurityException.class, () -> HttpRelayClient.create(s, Duration.ofSeconds(1)));
    }

    private static RelayClient.Response parse(int status, String ct, String body) {
        return HttpRelayClient.parse(status, Optional.ofNullable(ct), body.getBytes(StandardCharsets.UTF_8));
    }

    @Test
    void parseContract() {
        assertInstanceOf(RelayClient.Issued.class, parse(201, "application/json", ISSUED));
        assertInstanceOf(RelayClient.Rejected.class, parse(422, "application/json", "{\"error\":\"rejected\"}"));
        assertInstanceOf(RelayClient.RateLimited.class,
                parse(429, "application/json", "{\"error\":\"rate_limited\",\"retry_after_s\":30}"));
        assertEquals("unauthorized", assertInstanceOf(RelayClient.Failed.class, parse(401, "application/json", "{\"error\":\"unauthorized\"}")).reason());
        for (int s : new int[] {200, 204, 302, 400, 404, 500, 503}) {
            assertEquals("status", assertInstanceOf(RelayClient.Failed.class, parse(s, "application/json", ISSUED)).reason());
        }
    }

    @Test
    void parseRejectsMalformed() {
        String[] bad = {
            ISSUED.replace("\"expires_in_s\":300", "\"expires_in_s\":\"300\""),
            ISSUED.replace("\"expires_in_s\":300", "\"expires_in_s\":3.5"),
            ISSUED.replace("}", ",\"code\":\"K7P2QX\"}"),
            ISSUED.replace("\"key_id\":\"k1\",", ""),
            ISSUED.replace("\"salt\":\"AAAAAAAAAAAAAAAAAAAAAA==\"", "\"salt\":\"!!\""),
            ISSUED.replace("\"sender_mode\":\"static\"", "\"sender_mode\":null"),
            "[]", "", "bukan json", "null",
        };
        for (String b : bad) {
            assertInstanceOf(RelayClient.Failed.class, parse(201, "application/json", b), b);
        }
        assertEquals("content_type", assertInstanceOf(RelayClient.Failed.class, parse(201, "text/html", ISSUED)).reason());
        assertEquals("content_type", assertInstanceOf(RelayClient.Failed.class, parse(201, null, ISSUED)).reason());
        assertInstanceOf(RelayClient.Failed.class, parse(422, "application/json", "{\"error\":\"lain\"}"));
        assertInstanceOf(RelayClient.Failed.class, parse(429, "application/json", "{\"error\":\"rate_limited\"}"));
        assertInstanceOf(RelayClient.Failed.class, parse(429, "application/json", "{\"error\":\"rate_limited\",\"retry_after_s\":\"30\"}"));
    }
}
