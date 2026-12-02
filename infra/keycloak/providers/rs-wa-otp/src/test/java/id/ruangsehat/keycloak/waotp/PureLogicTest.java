package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.fasterxml.jackson.databind.JsonNode;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HexFormat;
import org.junit.jupiter.api.Test;
import org.keycloak.util.JsonSerialization;

/** Logika murni yang dipakai bersama Rust: normalisasi nomor (crates/phone-id) dan MAC tantangan (crates/otp-relay). */
class PureLogicTest {
    private static final ChallengeMac.Fields F =
            new ChallengeMac.Fields(new byte[16], "c", "korporat", "a", "login", "+6281234567890");

    /** Vektor bersama dengan crates/phone-id; path diberikan skrip pemeriksaan. */
    @Test
    void phoneVectorsAgreeWithRust() throws IOException {
        JsonNode all = JsonSerialization.readValue(Files.readAllBytes(vectors("rs.phoneVectors")), JsonNode.class);
        assertTrue(all.size() >= 45);
        for (JsonNode v : all) {
            String want = v.get("login").isNull() ? null : v.get("login").asText();
            assertEquals(want, PhoneId.normalizeLogin(v.get("input").asText()));
        }
        assertNull(PhoneId.normalizeLogin(null));
    }

    @Test
    void macVectorsAgreeWithRust() throws IOException {
        JsonNode all = JsonSerialization.readValue(Files.readAllBytes(vectors("rs.macVectors")), JsonNode.class);
        assertEquals(9, all.size());
        HexFormat h = HexFormat.of();
        for (JsonNode v : all) {
            byte[] mac = ChallengeMac.sign(h.parseHex(v.get("key").asText()), new ChallengeMac.Fields(
                    h.parseHex(v.get("salt").asText()), v.get("challenge_id").asText(), v.get("realm").asText(),
                    v.get("account_ref").asText(), v.get("purpose").asText(), v.get("recipient").asText()), v.get("code").asText());
            assertEquals(v.get("mac").asText(), h.formatHex(mac));
        }
    }

    @Test
    void everyMacFieldIsBound() {
        byte[] key = new byte[32];
        byte[] ok = ChallengeMac.sign(key, F, "ZZ9ZZ9");
        assertTrue(ChallengeMac.matches(key, F, "ZZ9ZZ9", ok));
        assertFalse(ChallengeMac.matches(key, F, "ZZ9ZZ8", ok));
        byte[] otherSalt = new byte[16];
        otherSalt[0] = 1;
        for (ChallengeMac.Fields f : new ChallengeMac.Fields[] {
            new ChallengeMac.Fields(otherSalt, "c", "korporat", "a", "login", "+6281234567890"),
            new ChallengeMac.Fields(new byte[16], "d", "korporat", "a", "login", "+6281234567890"),
            new ChallengeMac.Fields(new byte[16], "c", "pasien", "a", "login", "+6281234567890"),
            new ChallengeMac.Fields(new byte[16], "c", "korporat", "b", "login", "+6281234567890"),
            new ChallengeMac.Fields(new byte[16], "c", "korporat", "a", "enroll", "+6281234567890"),
            new ChallengeMac.Fields(new byte[16], "c", "korporat", "a", "login", "+6281234567891"),
            new ChallengeMac.Fields(new byte[16], "ck", "orporat", "a", "login", "+6281234567890")}) {
            assertFalse(ChallengeMac.matches(key, f, "ZZ9ZZ9", ok));
        }
        key[0] = 1;
        assertFalse(ChallengeMac.matches(key, F, "ZZ9ZZ9", ok));
    }

    @Test
    void codeFormat() {
        assertEquals("ZZ9ZZ9", ChallengeMac.normalizeCode(" zz9-zz9 "));
        for (String bad : new String[] {null, "", "ZZ9ZZ", "ZZ9ZZ99", "ZZ9ZZ_", "ZZ9ZZ\n", "ZZ9ZZ٠", "\u00df9ZZ9", "\u017fZ9ZZ9",
            "Z".repeat(33)}) {
            assertNull(ChallengeMac.normalizeCode(bad));
        }
    }

    /** Path vektor dari properti sistem yang diisi scripts/keycloak-provider-check.sh; pesan jelas bila kosong. */
    private static Path vectors(String property) {
        String value = System.getProperty(property);
        if (value == null || value.isBlank()) {
            throw new IllegalStateException("properti sistem " + property
                    + " belum diisi; jalankan lewat scripts/keycloak-provider-check.sh");
        }
        return Path.of(value);
    }
}
