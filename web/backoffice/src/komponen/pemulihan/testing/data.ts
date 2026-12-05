// Data uji sintetis layar pemulihan akses HR (A32-T15 P8a, P8b, P9). Nama, email, dan nomor adalah contoh.
import axe from "axe-core";
import type { KlienPemulihan } from "../../../lib/pemulihan/klien.ts";
import { galatPemulihan } from "../../../lib/pemulihan/klien.ts";
import type { DetailPemulihan, ItemPemulihan, VerifikasiTercatat } from "../../../lib/pemulihan/model.ts";

export const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f8057";
export const ID_2 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f8058";
export const PERUSAHAAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f0001";
export const PEER_OK = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f0101";
export const PEER_TOLAK = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f0102";
export const VERIF = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f0201";
export const URL_BUKTI = "https://storage.contoh.test/bukti?X-Amz-Signature=rahasia-uji-123";
export const NOMOR_KANTOR = "02100000099";

/** Jam uji: Senin 1 Maret 2027 10.30 WIB. */
export const SEKARANG = Date.parse("2027-03-01T03:30:00Z");

export const item = (o: Partial<ItemPemulihan> = {}): ItemPemulihan => ({
  request_id: ID,
  status: "new",
  channel: "public_form",
  corporate_client_id: PERUSAHAAN,
  corporate_legal_name: "PT Sintetis Pulih",
  requester_email_masked: "b***@contoh.co.id",
  created_at: "2027-03-01T03:00:00Z",
  updated_at: "2027-03-01T03:02:00Z",
  last_reason_code: null,
  ...o,
});

export const verifikasi = (o: Partial<VerifikasiTercatat> = {}): VerifikasiTercatat => ({
  verification_id: VERIF,
  route: "j1",
  outcome: "confirmed",
  verified_by_me: false,
  bound: true,
  created_at: "2027-03-01T04:00:00Z",
  contact_name: null,
  note: null,
  ...o,
});

export const detail = (o: Partial<DetailPemulihan> = {}): DetailPemulihan => ({
  request_id: ID,
  status: "new",
  channel: "public_form",
  reason_code: "lost_number",
  created_at: "2027-03-01T03:00:00Z",
  approved_at: null,
  unverified_requester_input: { name: "Budi Isian", note: "Ponsel hilang di kereta" },
  account_display: "Budi Santoso",
  account_email_masked: "b***@contoh.co.id",
  corporate_client_id: PERUSAHAAN,
  corporate_legal_name: "PT Sintetis Pulih",
  other_active_hr: 2,
  j3_available_at: "2027-03-03T03:00:00Z",
  office_phone_recently_changed: false,
  requester_is_registrant: true,
  recorded_by_me: false,
  peer_responses: [],
  verifications: [],
  history: [{ version: 1, from_status: null, to_status: "new", actor_type: "anonymous", created_at: "2027-03-01T03:00:00Z", reason_code: null }],
  ...o,
});

export const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
export const gagal = (status: number, badan: unknown = {}, konteks?: Parameters<typeof galatPemulihan>[2]) =>
  Promise.resolve(galatPemulihan(status, badan, konteks));

export function klienUji(o: Partial<KlienPemulihan> = {}): KlienPemulihan {
  return {
    antrean: () => ok({ items: [item()], hasMore: false, nextCursor: null }),
    detail: () => ok(detail()),
    catat: () => ok(null),
    ambil: () => ok(null),
    verifikasi: () => ok(null),
    buktiUrl: () => ok({ url: URL_BUKTI, expires_at: new Date(Date.now() + 300_000).toISOString(), mime_type: "application/pdf", size_bytes: 10 }),
    setujui: () => ok(null),
    tolak: () => ok(null),
    tutupPenyalahgunaan: () => ok(null),
    batalkan: () => ok(null),
    ...o,
  };
}

/** axe-core, tag WCAG 2.x A/AA + praktik terbaik (pola `koreksi.test.tsx`); kontras diperiksa `pnpm kontras`. */
export async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

/**
 * Isian bernama atau berlabel kode, OTP, password, atau kode pemulihan (ADR-032 7.3: petugas dilarang meminta atau
 * menerima kode OTP, password, atau kode pemulihan; rancangan W8). Teks pengingat larangan bukan isian.
 */
export function isianTerlarang(wadah: HTMLElement): string[] {
  const out: string[] = [];
  const pola = /\b(kode|code|otp|password|kata sandi|pin)\b/i;
  for (const el of Array.from(wadah.querySelectorAll("input, textarea, select"))) {
    const e = el as HTMLInputElement;
    if (e.type === "password") out.push(`password: ${e.name || e.id}`);
    if (pola.test(e.name) || pola.test(e.id) || pola.test(e.getAttribute("autocomplete") ?? "")) out.push(`nama: ${e.name || e.id}`);
    const label = e.labels === null ? "" : Array.from(e.labels).map((l) => l.textContent).join(" ");
    if (pola.test(label)) out.push(`label: ${label}`);
  }
  return out;
}
