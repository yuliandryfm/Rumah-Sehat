import { createHash } from "node:crypto";

/**
 * Hash subjek sesi untuk mengikat niat jawaban rekan di `sessionStorage` (review keamanan A32-T15 C-3,
 * KEPUTUSAN-1083). Dihitung di server dari `sub` token sesi BFF; `sub` mentah tidak pernah dikirim ke browser.
 * SHA-256 dengan awalan domain: pembanding kesamaan subjek sebelum dan sesudah login ulang, bukan rahasia.
 */
export function hashSubjek(sub: string): string {
  return createHash("sha256").update(`rs-korporat:niat-pemulihan:v1:${sub}`).digest("hex");
}
