// Email yang dikirim Keycloak lewat relay ADR-026 ke tiruan SES (KHUSUS E2E). Tiruan SES menulis setiap pesan
// mentah sebagai `<n>.eml` di direktori kerja skrip e2e (infra/keycloak/test/SesTiruan.java).

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { E2E } from "./lingkungan.ts";

interface Bagian {
  readonly header: string;
  readonly isi: string;
}

function pisahHeader(mentah: string): Bagian {
  const i = mentah.search(/\r?\n\r?\n/);
  if (i === -1) return { header: mentah, isi: "" };
  return { header: mentah.slice(0, i), isi: mentah.slice(i).replace(/^\r?\n\r?\n/, "") };
}

function nilaiHeader(header: string, nama: string): string {
  const dilipat = header.replace(/\r?\n[ \t]+/g, " ");
  const m = new RegExp(`^${nama}:\\s*(.*)$`, "im").exec(dilipat);
  return m?.[1]?.trim() ?? "";
}

function dekode(isi: string, encoding: string): string {
  const e = encoding.toLowerCase();
  if (e === "base64") return Buffer.from(isi.replace(/\s+/g, ""), "base64").toString("utf8");
  if (e === "quoted-printable") {
    const bytes = isi
      .replace(/=\r?\n/g, "")
      .replace(/=([0-9A-Fa-f]{2})/g, (_s, h: string) => String.fromCharCode(parseInt(h, 16)));
    return Buffer.from(bytes, "latin1").toString("utf8");
  }
  return isi;
}

/** Semua teks terdekode (text/plain dan text/html) dari pesan MIME sederhana, termasuk multipart bersarang. */
function teksPesan(b: Bagian): string {
  const jenis = nilaiHeader(b.header, "Content-Type");
  const batas = /boundary="?([^";]+)"?/i.exec(jenis)?.[1];
  if (/^multipart\//i.test(jenis) && batas !== undefined) {
    return b.isi
      .split(`--${batas}`)
      .slice(1)
      .filter((p) => !p.startsWith("--"))
      .map((p) => teksPesan(pisahHeader(p.replace(/^\r?\n/, ""))))
      .join("\n");
  }
  return dekode(b.isi, nilaiHeader(b.header, "Content-Transfer-Encoding"));
}

export interface Email {
  readonly berkas: string;
  readonly kepada: string;
  readonly teks: string;
}

function semua(): Email[] {
  const dir = E2E.direktoriEmail();
  return readdirSync(dir)
    .filter((f) => f.endsWith(".eml"))
    .sort((a, b) => Number.parseInt(a, 10) - Number.parseInt(b, 10))
    .map((f) => {
      const b = pisahHeader(readFileSync(join(dir, f), "utf8"));
      return { berkas: f, kepada: nilaiHeader(b.header, "To").toLowerCase(), teks: teksPesan(b) };
    });
}

/** Menunggu email baru untuk `kepada` (yang belum pernah diambil) sampai `batasMs`. */
export async function tungguEmail(kepada: string, sudah: ReadonlySet<string> = new Set(), batasMs = 90_000): Promise<Email> {
  const akhir = Date.now() + batasMs;
  const tujuan = kepada.toLowerCase();
  while (Date.now() < akhir) {
    const e = semua().find((m) => m.kepada.includes(tujuan) && !sudah.has(m.berkas));
    if (e !== undefined) return e;
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`email untuk ${kepada} tidak masuk dalam ${String(batasMs / 1000)} detik`);
}

export function emailUntuk(kepada: string): Email[] {
  const tujuan = kepada.toLowerCase();
  return semua().filter((m) => m.kepada.includes(tujuan));
}

/** Tautan token aksi Keycloak (aktivasi: verifikasi email, atur password, daftar TOTP). */
export function tautanAksi(e: Email): string {
  const m = /(https?:\/\/[^\s"'<>]+\/login-actions\/action-token\?[^\s"'<>]+)/.exec(e.teks);
  if (m?.[1] === undefined) throw new Error(`email ${e.berkas} tanpa tautan token aksi`);
  return m[1].replace(/&amp;/g, "&");
}
