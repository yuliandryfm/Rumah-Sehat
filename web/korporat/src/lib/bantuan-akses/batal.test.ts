import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";
import { PESAN_TERHUBUNG_BATAL, bacaTokenFragmen, buatKlienBantuan, galatBatal } from "./klien.ts";

const TOKEN = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_AbCdE";
const BASIS = "https://member.contoh.test";

// trace: ADR-032 7.3 Masa tunggu langkah 1 (tautan "Bukan saya, batalkan")
describe("token fragmen halaman batal (KEPUTUSAN-1006, review keamanan S-07)", () => {
  test("bentuk persis #t=<43 karakter base64url> diterima", () => {
    expect(TOKEN).toHaveLength(43);
    expect(bacaTokenFragmen(`#t=${TOKEN}`)).toBe(TOKEN);
  });

  test.each([
    ["kosong", ""],
    ["tanpa kunci", `#${TOKEN}`],
    ["kunci lain", `#token=${TOKEN}`],
    ["kunci huruf besar", `#T=${TOKEN}`],
    ["parameter tambahan", `#t=${TOKEN}&x=1`],
    ["kunci ganda", `#t=${TOKEN}&t=${TOKEN}`],
    ["42 karakter", `#t=${TOKEN.slice(1)}`],
    ["44 karakter", `#t=${TOKEN}A`],
    ["karakter base64 standar", `#t=${TOKEN.slice(0, 42)}+`],
    ["garis miring", `#t=${TOKEN.slice(0, 42)}/`],
    ["padding", `#t=${TOKEN.slice(0, 42)}=`],
    ["persen-enkode", `#t=${TOKEN.slice(0, 40)}%41`],
    ["spasi", `#t=${TOKEN} `],
    ["query bukan fragmen", `?t=${TOKEN}`],
  ])("negatif: %s → null (tanpa panggilan API)", (_nama, hash) => {
    expect(bacaTokenFragmen(hash)).toBeNull();
  });
});

describe("klien pembatalan token", () => {
  const tangkap = (status: number, badan: unknown) => {
    const permintaan: Request[] = [];
    const f = ((r: Request) => {
      permintaan.push(r);
      return Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));
    }) as typeof fetch;
    return { permintaan, f };
  };

  test("200: POST ke path publik tetap, token hanya di badan (bukan URL), tanpa cookie, tanpa CSRF", async () => {
    const { permintaan, f } = tangkap(200, amplop({ status: "cancelled" }));
    expect(await buatKlienBantuan({ basis: BASIS, fetch: f }).batalkan(TOKEN)).toEqual({ ok: true, data: null });
    expect(permintaan.map((r) => `${r.method} ${r.url}`)).toEqual([`POST ${BASIS}/v1/public/corporate-access-recovery-cancellations`]);
    const r = permintaan[0];
    expect(r?.url).not.toContain(TOKEN);
    expect(r?.credentials).toBe("omit");
    expect(r?.headers.get("x-csrf-token")).toBeNull();
    expect(JSON.parse((await r?.text()) ?? "{}")).toEqual({ token: TOKEN });
  });

  test("negatif: token berformat salah tidak pernah dikirim", async () => {
    const { permintaan, f } = tangkap(200, amplop({ status: "cancelled" }));
    const k = buatKlienBantuan({ basis: BASIS, fetch: f });
    for (const t of ["", TOKEN.slice(1), `${TOKEN}A`, `${TOKEN.slice(0, 42)}+`]) {
      expect(await k.batalkan(t)).toMatchObject({ ok: false, status: 404 });
    }
    expect(permintaan).toEqual([]);
  });

  test("negatif: 404 3001 → pesan seragam tidak berlaku; 429 → jalur lain tanpa bergantung IP (S-04); jaringan → status 0", async () => {
    const { f } = tangkap(404, amplopGalat(RC.tidakDitemukan));
    expect(await buatKlienBantuan({ basis: BASIS, fetch: f }).batalkan(TOKEN)).toEqual(galatBatal(404));
    expect(galatBatal(404).pesan).toBe("Tautan ini tidak berlaku lagi. Tautan mungkin sudah dipakai atau kedaluwarsa, atau permintaannya sudah selesai.");
    expect(galatBatal(429).pesan).toBe(
      "Terlalu banyak permintaan. Coba lagi beberapa saat lagi, atau masuk ke Member Area HR dan batalkan dari pemberitahuan di sana, atau hubungi Layanan Pelanggan.",
    );
    expect(galatBatal(503).pesan).toBe("Layanan sedang tidak dapat memproses permintaan. Coba lagi nanti.");
    expect(galatBatal(500).pesan).toBe("Permintaan belum terkirim. Coba lagi.");
    const tolak = (() => Promise.reject(new TypeError("fetch failed"))) as typeof fetch;
    expect(await buatKlienBantuan({ basis: BASIS, fetch: tolak }).batalkan(TOKEN)).toEqual({ ok: false, status: 0, pesan: PESAN_TERHUBUNG_BATAL, isian: {} });
  });
});

describe("kode halaman bantuan akses (review keamanan S-05, S-07)", () => {
  const akar = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
  const berkas = [
    ...["lib/bantuan-akses", "komponen/bantuan-akses", "app/(publik)/bantuan-akses", "app/(publik)/bantuan-akses/batal"].flatMap((d) =>
      readdirSync(join(akar, d))
        .filter((n) => /\.tsx?$/.test(n) && !n.includes(".test."))
        .map((n) => join(akar, d, n)),
    ),
  ];

  test("negatif: tanpa window.open, localStorage, sessionStorage, console, atau sendBeacon di kode halaman", () => {
    expect(berkas.length).toBeGreaterThanOrEqual(6);
    for (const b of berkas) {
      const teks = readFileSync(b, "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "");
      expect(teks, b).not.toMatch(/window\.open|localStorage|sessionStorage|console\.|sendBeacon/);
    }
  });

  /**
   * Rantai tata letak halaman batal (review keamanan b3776a5 C-1): setiap `layout`/`template` dari folder halaman
   * sampai `app/`, termasuk grup `(publik)` bila kelak dibuat. Dipindai dinamis supaya layout baru ikut terjaga.
   */
  const rantaiLayout = (): string[] => {
    const hasil: string[] = [];
    const segmen = ["app", "(publik)", "bantuan-akses", "batal"];
    for (let i = segmen.length; i >= 1; i--) {
      const folder = join(akar, ...segmen.slice(0, i));
      for (const n of readdirSync(folder)) {
        if (/^(layout|template)\.(tsx?|jsx?)$/.test(n)) hasil.push(join(folder, n));
      }
    }
    return hasil;
  };

  test("rantai layout halaman batal ditemukan (minimal app/layout.tsx)", () => {
    expect(rantaiLayout()).toContain(join(akar, "app/layout.tsx"));
  });

  test("negatif (review keamanan R-01 dan C-1, KEPUTUSAN-1005): halaman batal dan rantai layout-nya tanpa next/link, next/navigation, useRouter, atau server action", () => {
    const batal = [
      join(akar, "komponen/bantuan-akses/BatalPemulihan.tsx"),
      join(akar, "app/(publik)/bantuan-akses/batal/page.tsx"),
      ...rantaiLayout(),
    ];
    expect(batal.length).toBeGreaterThanOrEqual(3);
    for (const b of batal) {
      const teks = readFileSync(b, "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "");
      expect(teks, b).not.toMatch(/next\/link|next\/navigation|next\/router|useRouter|redirect\(|["']use server["']|<form\b/);
    }
  });
});
