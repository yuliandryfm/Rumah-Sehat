// Test teks image Keycloak kustom (A32-T2, ADR-032 butir 11, KEPUTUSAN-791). Dijalankan tanpa Docker (verify/CI);
// isi image hasil build diperiksa scripts/keycloak-check.sh mode ephemeral ("isi image Keycloak kustom").
// Invarian: kedua image dasar dipin digest dan sama dengan pin lain di repo; provider dibangun dengan kunci checksum
// ADR-035 yang sama dengan langkah verify; JAR ada sebelum `kc.sh build`; tahap akhir hanya hasil build; konteks
// build dibatasi daftar izin; compose lokal dan keycloak-check memakai image ini tanpa menimpa isinya lewat volume.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";

const akar = fileURLToPath(new URL("../../", import.meta.url));
const baca = (p: string): string => readFileSync(join(akar, p), "utf8");

const DIGEST = /@sha256:[0-9a-f]{64}$/;
const KUNCI =
  "RUN chown -R root:root /opt/keycloak && chmod -R go-w /opt/keycloak && chown -R 1000:0 /opt/keycloak/data && " +
  "chmod -R u+rwX,g+rwX /opt/keycloak/data";
const KEYCLOAK = "quay.io/keycloak/keycloak:26.8.2";
// Settings Maven tahap provider: hanya mirror Google Maven Central ber-ID central (KEPUTUSAN-861, amandemen ADR-035).
const MIRROR_CENTRAL =
  "<settings><mirrors><mirror><id>central</id><mirrorOf>central</mirrorOf>" +
  "<url>https://maven-central.storage-download.googleapis.com/maven2/</url></mirror>" +
  // Mirror kedua blocked=true: repositori eksternal selain central ditolak sebelum dihubungi (KEPUTUSAN-865).
  "<mirror><id>blocked-external</id><mirrorOf>external:*,!central</mirrorOf><url>http://0.0.0.0/</url>" +
  "<blocked>true</blocked></mirror></mirrors></settings>";

/** Baris instruksi Dockerfile tanpa komentar; baris lanjutan `\` digabung. */
function instruksi(teks: string): string[] {
  const hasil: string[] = [];
  let kini = "";
  for (const mentah of teks.split("\n")) {
    const b = mentah.trim();
    if (kini === "" && (b === "" || b.startsWith("#"))) continue;
    if (b.endsWith("\\")) {
      kini += `${b.slice(0, -1).trim()} `;
      continue;
    }
    hasil.push((kini + b).trim());
    kini = "";
  }
  return hasil;
}

/** Galat Dockerfile terhadap acuan; kosong bila sesuai. `mavenImage` adalah pin di keycloak-provider-check.sh. */
function periksaDockerfile(teks: string, mavenImage: string, jar: string): string[] {
  const galat: string[] = [];
  const ins = instruksi(teks);
  const from = ins.filter((i) => /^FROM\s/i.test(i)).map((i) => i.split(/\s+/));
  if (from.length !== 3) galat.push(`jumlah FROM ${String(from.length)}, harus 3`);
  for (const f of from) {
    if (!DIGEST.test(f[1] ?? "")) galat.push(`FROM tanpa digest: ${f.join(" ")}`);
  }
  const kata = (tahap: number, ke: number): string => from[tahap]?.[ke] ?? "";
  if (kata(0, 1) !== mavenImage || kata(0, 3) !== "provider") galat.push("tahap 1 bukan image Maven verify");
  if (!kata(1, 1).startsWith(`${KEYCLOAK}@`) || kata(1, 3) !== "builder") galat.push("tahap 2 bukan Keycloak");
  if (kata(2, 1) !== kata(1, 1) || (from[2] ?? []).length !== 2) galat.push("tahap akhir bukan image dasar yang sama");
  for (const i of ins) {
    if (/^(ADD|ARG|ONBUILD|VOLUME)\s/i.test(i)) galat.push(`instruksi terlarang: ${i}`);
    if (/\b(curl|wget)\b/.test(i)) galat.push(`unduhan di luar Maven: ${i}`);
    if (/^ENV\s/i.test(i) && /PASSWORD|SECRET|TOKEN|_KEY/i.test(i)) galat.push(`rahasia di ENV: ${i}`);
    // RUN --mount dapat memasang isi image lain lewat `from=` tanpa melewati aturan --from di bawah; tidak dipakai,
    // jadi dilarang seluruhnya (catatan N2 review ulang A32-T2).
    if (/(^|\s)--mount(=|\s)/.test(i)) galat.push(`RUN --mount terlarang: ${i}`);
    if (/-Daether\.|--settings|-Dmaven\.wagon|\s-o\s|--offline|-Dmaven\.resolver/.test(i)) {
      galat.push(`opsi Maven yang dapat melonggarkan kunci checksum: ${i}`);
    }
  }
  const mvn = ins.find((i) => i.includes(" mvn "));
  // Tepat satu penulisan settings: penulisan kedua dapat menimpa mirror sesudah diperiksa (temuan F4a review mirror).
  const tulisSettings = ins.join("\n").split(">/tmp/settings.xml").length - 1;
  if (tulisSettings !== 1) galat.push(`penulisan /tmp/settings.xml ${String(tulisSettings)} kali, harus 1`);
  for (const wajib of [
    "unset MAVEN_OPTS MAVEN_ARGS MAVEN_CONFIG JAVA_TOOL_OPTIONS",
    "--strict-checksums",
    "-s /tmp/settings.xml -gs /tmp/settings.xml",
    // Mirror Google Maven Central ber-ID central (KEPUTUSAN-861): ID lain memutus ikatan ke checksums-central.sha512.
    `printf '%s' '${MIRROR_CENTRAL}' >/tmp/settings.xml`,
    "-Dmaven.repo.local=/tmp/repo",
    `cp target/${jar} /build/rs-wa-otp.jar`,
  ]) {
    if (!(mvn ?? "").includes(wajib)) galat.push(`build provider tanpa: ${wajib}`);
  }
  const awalAkhir = ins.findIndex((i) => i === from[2]?.join(" "));
  const salinJar = ins.findIndex((i) => /^COPY --from=provider .* \/opt\/keycloak\/providers\/rs-wa-otp\.jar$/.test(i));
  const build = ins.findIndex((i) => i === "RUN /opt/keycloak/bin/kc.sh build");
  if (salinJar < 0 || build < 0 || salinJar > build) galat.push("JAR provider wajib disalin sebelum kc.sh build");
  if (!ins.includes("COPY keycloak.conf /opt/keycloak/conf/keycloak.conf")) galat.push("keycloak.conf tidak disalin");
  for (const tema of ["ruang-sehat", "ruang-sehat-korporat", "ruang-sehat-pasien", "ruang-sehat-admin"]) {
    if (!ins.includes(`COPY themes/${tema} /opt/keycloak/themes/${tema}`)) galat.push(`tema ${tema} tidak disalin`);
  }
  const env = ins.filter((i) => /^ENV\s/i.test(i));
  if (JSON.stringify(env) !== JSON.stringify(["ENV KC_DB=postgres", "ENV KC_HEALTH_ENABLED=true"])) {
    galat.push(`opsi build di luar acuan: ${JSON.stringify(env)}`);
  }
  // Setiap --from= menunjuk tahap yang didefinisikan atau image ber-digest (temuan F3 review keamanan 5f487ea).
  const tahap = new Set(from.map((f) => f[3]).filter((n): n is string => n !== undefined));
  for (const i of ins) {
    for (const m of i.matchAll(/--from=(\S+)/g)) {
      const sumber = m[1] ?? "";
      if (!tahap.has(sumber) && !DIGEST.test(sumber)) galat.push(`--from tanpa tahap atau digest: ${sumber}`);
    }
  }
  // Penguncian distribusi sesudah build, sebagai root (F1 review keamanan 5f487ea, KEPUTUSAN-792).
  const kunci = ins.indexOf(KUNCI);
  if (kunci < 0 || ins[kunci - 1] !== "USER root" || kunci < build) {
    galat.push("penguncian /opt/keycloak sesudah kc.sh build sebagai root tidak ada");
  }
  if (awalAkhir >= 0) {
    const akhir = ins.slice(awalAkhir + 1);
    const acuan = [
      "COPY --from=builder /opt/keycloak/ /opt/keycloak/",
      "USER root",
      "RUN chown root:root /opt/keycloak && chmod 755 /opt/keycloak",
      "USER 1000",
      'ENTRYPOINT ["/opt/keycloak/bin/kc.sh"]',
    ];
    if (JSON.stringify(akhir) !== JSON.stringify(acuan)) galat.push(`tahap akhir di luar acuan: ${JSON.stringify(akhir)}`);
  }
  const user = ins.filter((i) => /^USER\s/i.test(i));
  if (user.at(-1) !== "USER 1000") galat.push("image akhir wajib berjalan sebagai USER 1000");
  return galat;
}

/**
 * Kunci keycloak.conf yang menyentuh HTTP, hostname, atau proxy; kosong bila tidak ada. Opsi itu hanya argumen lokal
 * (KEPUTUSAN-792) atau milik A32-T9/EN-15 untuk staging dan production (TD-171), tidak pernah dibakukan di image
 * lewat keycloak.conf yang disalin sebelum `kc.sh build` (catatan N1 review ulang A32-T2).
 */
function periksaKonfigurasi(teks: string): string[] {
  return teks
    .split("\n")
    .map((b) => b.trim())
    .filter((b) => b !== "" && !b.startsWith("#"))
    .map((b) => (b.split("=")[0] ?? "").trim())
    .filter((kunci) => /^(http|https|hostname|proxy)(-|$)/.test(kunci))
    .map((kunci) => `opsi ${kunci} di keycloak.conf`);
}

/** Galat bagian layanan `keycloak` di compose lokal; kosong bila sesuai. */
function periksaCompose(teks: string): string[] {
  const galat: string[] = [];
  if (teks.includes("quay.io/keycloak/keycloak")) galat.push("compose masih memakai image Keycloak dasar");
  const m = /\n {2}keycloak:\n((?: {4}.*\n|\n)*)/.exec(teks);
  const blok = m?.[1] ?? "";
  for (const wajib of ["    build:\n      context: ../keycloak\n      dockerfile: Dockerfile\n", "    image: ruang-sehat/keycloak:lokal\n"]) {
    if (!blok.includes(wajib)) galat.push(`layanan keycloak tanpa: ${wajib.trim()}`);
  }
  if (/\/opt\/keycloak\/(conf|themes|providers)/.test(blok)) galat.push("volume menimpa isi image Keycloak");
  const perintah = '    command: ["start", "--optimized", "--http-enabled=true", "--hostname-strict=false"]\n';
  if (!blok.includes(perintah) || blok.includes("start-dev\"")) galat.push("layanan keycloak bukan start --optimized");
  return galat;
}

const dockerfile = baca("infra/keycloak/Dockerfile");
const pemeriksaProvider = baca("scripts/keycloak-provider-check.sh");
const mavenImage = /^IMG="([^"]+)"$/m.exec(pemeriksaProvider)?.[1] ?? "";
const pom = baca("infra/keycloak/providers/rs-wa-otp/pom.xml");
const jar = `${/<artifactId>(rs-wa-otp)<\/artifactId>/.exec(pom)?.[1] ?? ""}-${/<artifactId>rs-wa-otp<\/artifactId>\s*<version>([^<]+)<\/version>/.exec(pom)?.[1] ?? ""}.jar`;

describe("Dockerfile image Keycloak kustom", () => {
  test("sesuai acuan dan memakai pin yang sama dengan langkah verify keycloak-provider", () => {
    expect(mavenImage).toMatch(DIGEST);
    expect(jar).toBe("rs-wa-otp-0.1.0.jar");
    expect(periksaDockerfile(dockerfile, mavenImage, jar)).toEqual([]);
  });

  test.each([
    ["digest image dasar dibuang", (t: string) => t.replace(/(FROM quay\.io\/keycloak\/keycloak:26\.8\.2)@sha256:[0-9a-f]{64}$/m, "$1"), "tahap akhir bukan image dasar yang sama"],
    ["digest Maven berbeda dari verify", (t: string) => t.replace("99e61abc", "00e61abc"), "tahap 1 bukan image Maven verify"],
    ["ADD unduhan", (t: string) => t.replace("RUN /opt/keycloak/bin/kc.sh build", "ADD https://contoh.invalid/x.jar /opt/keycloak/providers/\nRUN /opt/keycloak/bin/kc.sh build"), "instruksi terlarang"],
    ["ARG", (t: string) => t.replace("ENV KC_DB=postgres", "ARG X\nENV KC_DB=postgres"), "instruksi terlarang"],
    ["kunci checksum dimatikan", (t: string) => t.replace("--strict-checksums", "--strict-checksums -Daether.artifactResolver.postProcessor.trustedChecksums=false"), "melonggarkan"],
    ["mode offline dari repositori bawaan", (t: string) => t.replace("--strict-checksums", "--strict-checksums -o"), "melonggarkan"],
    ["settings kosong dibuang", (t: string) => t.replace(" -s /tmp/settings.xml -gs /tmp/settings.xml", ""), "build provider tanpa"],
    ["mirror central dibuang", (t: string) => t.replace(MIRROR_CENTRAL, "<settings/>"), "build provider tanpa"],
    ["ID mirror bukan central", (t: string) => t.replace("<id>central</id>", "<id>google-maven-central</id>"), "build provider tanpa"],
    ["mirror pemblokir dibuang", (t: string) => t.replace(/<mirror><id>blocked-external<\/id>.*?<\/mirror>/, ""), "build provider tanpa"],
    ["pemblokir tidak memblokir", (t: string) => t.replace("<blocked>true</blocked>", "<blocked>false</blocked>"), "build provider tanpa"],
    ["penulisan settings kedua", (t: string) => t.replace(">/tmp/settings.xml \\\n", ">/tmp/settings.xml \\\n    && printf '%s' '<settings/>' >/tmp/settings.xml \\\n"), "penulisan /tmp/settings.xml 2 kali"],
    ["JAR sesudah kc.sh build", (t: string) => {
      const salin = /^COPY --from=provider .*$/m.exec(t)?.[0] ?? "";
      return t.replace(`${salin}\n`, "").replace("RUN /opt/keycloak/bin/kc.sh build", `RUN /opt/keycloak/bin/kc.sh build\n${salin}`);
    }, "sebelum kc.sh build"],
    ["tahap akhir menambah instruksi", (t: string) => t.replace('ENTRYPOINT ["/opt/keycloak/bin/kc.sh"]', 'USER root\nENTRYPOINT ["/opt/keycloak/bin/kc.sh"]'), "tahap akhir di luar acuan"],
    ["rahasia di ENV", (t: string) => t.replace("ENV KC_HEALTH_ENABLED=true", "ENV KC_HEALTH_ENABLED=true\nENV KC_DB_PASSWORD=x"), "rahasia di ENV"],
    ["image akhir tetap root", (t: string) => t.replace(/^USER 1000$/m, ""), "USER 1000"],
    ["opsi build basis data dibuang", (t: string) => t.replace("ENV KC_DB=postgres\n", ""), "opsi build di luar acuan"],
    ["opsi build kesehatan dibuang", (t: string) => t.replace("ENV KC_HEALTH_ENABLED=true\n", ""), "opsi build di luar acuan"],
    ["tema korporat tidak disalin", (t: string) => t.replace("COPY themes/ruang-sehat-korporat /opt/keycloak/themes/ruang-sehat-korporat\n", ""), "tema ruang-sehat-korporat"],
    ["penguncian dibuang", (t: string) => t.replace("    && chmod -R go-w /opt/keycloak \\\n", ""), "penguncian /opt/keycloak"],
    ["penguncian sebelum kc.sh build", (t: string) => t.replace("RUN /opt/keycloak/bin/kc.sh build\n", "").replace("    && chmod -R u+rwX,g+rwX /opt/keycloak/data\n", "    && chmod -R u+rwX,g+rwX /opt/keycloak/data\nUSER 1000\nRUN /opt/keycloak/bin/kc.sh build\n"), "penguncian /opt/keycloak"],
    ["RUN --mount dari image lain", (t: string) => t.replace("RUN /opt/keycloak/bin/kc.sh build\n", "RUN --mount=type=bind,from=docker.io/x/y:latest,target=/m true\nRUN /opt/keycloak/bin/kc.sh build\n"), "RUN --mount terlarang"],
    ["COPY dari image jarak jauh tanpa digest", (t: string) => t.replace("RUN /opt/keycloak/bin/kc.sh build\n", "COPY --from=docker.io/x/y:latest /a /opt/keycloak/providers/\nRUN /opt/keycloak/bin/kc.sh build\n"), "--from tanpa tahap atau digest"],
  ])("merah: %s", (_nama, ubah, pesan) => {
    const diubah = ubah(dockerfile);
    expect(diubah).not.toBe(dockerfile);
    expect(periksaDockerfile(diubah, mavenImage, jar).join("\n")).toContain(pesan);
  });
});

describe("keycloak.conf yang dibakukan di image", () => {
  const konfigurasi = baca("infra/keycloak/keycloak.conf");
  test("tanpa opsi HTTP, hostname, atau proxy", () => {
    expect(periksaKonfigurasi(konfigurasi)).toEqual([]);
  });

  test.each([
    ["http-enabled"],
    ["http-port"],
    ["https-port"],
    ["hostname"],
    ["hostname-strict"],
    ["proxy-headers"],
  ])("merah: %s", (kunci) => {
    expect(periksaKonfigurasi(`${konfigurasi}\n${kunci}=x\n`)).toEqual([`opsi ${kunci} di keycloak.conf`]);
    expect(periksaKonfigurasi(`${konfigurasi}\n  ${kunci} = x\n`)).toEqual([`opsi ${kunci} di keycloak.conf`]);
  });

  test("komentar dan opsi lain tidak ditolak", () => {
    expect(periksaKonfigurasi("# http-enabled=true\nspi-events-listener--email--include-events=UPDATE_PASSWORD\n")).toEqual([]);
  });
});

describe("konteks build (.dockerignore)", () => {
  test("daftar izin persis: hanya berkas yang disalin Dockerfile", () => {
    const baris = baca("infra/keycloak/.dockerignore")
      .split("\n")
      .map((b) => b.trim())
      .filter((b) => b !== "" && !b.startsWith("#"));
    expect(baris).toEqual([
      "*",
      "!keycloak.conf",
      "!themes/ruang-sehat/",
      "!themes/ruang-sehat-korporat/",
      "!themes/ruang-sehat-pasien/",
      "!themes/ruang-sehat-admin/",
      "!providers/rs-wa-otp/pom.xml",
      "!providers/rs-wa-otp/.mvn/maven.config",
      "!providers/rs-wa-otp/.mvn/checksums/",
      "!providers/rs-wa-otp/src/",
    ]);
  });
});

describe("pemakai image", () => {
  const compose = baca("infra/local/compose.yaml");
  test("compose lokal membangun image kustom tanpa volume yang menimpa isinya", () => {
    expect(periksaCompose(compose)).toEqual([]);
  });

  test.each([
    ["image dasar kembali", (t: string) => t.replace("    image: ruang-sehat/keycloak:lokal\n", `    image: ${KEYCLOAK}\n`)],
    ["tema dipasang volume", (t: string) => t.replace("    pull_policy: build\n", "    pull_policy: build\n    volumes:\n      - ../keycloak/themes/ruang-sehat:/opt/keycloak/themes/ruang-sehat:ro\n")],
    ["build dibuang", (t: string) => t.replace("    build:\n      context: ../keycloak\n      dockerfile: Dockerfile\n", "")],
    ["kembali ke start-dev", (t: string) => t.replace('    command: ["start", "--optimized", "--http-enabled=true", "--hostname-strict=false"]\n', '    command: ["start-dev"]\n')],
  ])("merah: %s", (_nama, ubah) => {
    const diubah = ubah(compose);
    expect(diubah).not.toBe(compose);
    expect(periksaCompose(diubah)).not.toEqual([]);
  });

  test("keycloak-check ephemeral membangun image ini dan tidak memasang konfigurasi atau tema di atasnya", () => {
    const skrip = baca("scripts/keycloak-check.sh");
    expect(skrip).toContain('docker build --iidfile "$KERJA/kc-image.id" -f "$DOCKERFILE_KC" "$ROOT/infra/keycloak"');
    expect(skrip).not.toMatch(/:\/opt\/keycloak\/(conf\/keycloak\.conf|themes|providers)/);
    expect(skrip).not.toContain("baca_image quay.io/keycloak/keycloak");
    expect(skrip).toContain('"$IMG_KC" start --optimized --http-enabled=true --hostname-strict=false');
    expect(skrip).not.toContain("start-dev");
    expect(skrip).toContain('tulis="$(find $k -path $k/data -prune -o -writable -print)"');
  });
});
