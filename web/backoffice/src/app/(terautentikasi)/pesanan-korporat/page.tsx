import { DaftarPesananKorporat } from "../../../komponen/pesanan-korporat/DaftarPesananKorporat.tsx";
import { saringanStatusDariUrl } from "../../../lib/pesanan-korporat/model.ts";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/**
 * Pesanan korporat untuk Layanan Pelanggan (US-1911 AC1, layar penjadwalan TD-738) dengan penanda klinik tanpa integrasi
 * aktif (TD-740(f)). `?status=paid_awaiting_schedule` membuka antrean penjadwalan; nilai tak dikenal diabaikan.
 * Otorisasi di API Rust.
 */
export default async function HalamanPesananKorporat({ searchParams }: { searchParams: Promise<Record<string, string | string[] | undefined>> }) {
  const { csrfToken } = await wajibSesi();
  const status = saringanStatusDariUrl((await searchParams)["status"]);
  return <DaftarPesananKorporat csrfToken={csrfToken} {...(status === undefined ? {} : { status })} />;
}
