import { DaftarInvoiceKorporat } from "../../../komponen/invoice/DaftarInvoiceKorporat.tsx";
import { saringanStatusDariUrl } from "../../../lib/invoice/model.ts";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/**
 * Invoice B2B untuk Keuangan: daftar, pembatalan, dan invoice pengganti (CR-047 Paket 5b, TD-441). `?status=overdue`
 * dari kartu Beranda (CR-055, KEPUTUSAN-1584); nilai tak dikenal diabaikan. Otorisasi di API Rust.
 */
export default async function HalamanInvoiceKorporat({ searchParams }: { searchParams: Promise<Record<string, string | string[] | undefined>> }) {
  const { csrfToken } = await wajibSesi();
  const status = saringanStatusDariUrl((await searchParams)["status"]);
  return <DaftarInvoiceKorporat csrfToken={csrfToken} {...(status === undefined ? {} : { status })} />;
}
