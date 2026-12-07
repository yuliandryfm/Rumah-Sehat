import { DaftarInvoiceKorporat } from "../../../komponen/invoice/DaftarInvoiceKorporat.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Invoice B2B untuk Keuangan: daftar, pembatalan, dan invoice pengganti (CR-047 Paket 5b, TD-441). Otorisasi di API Rust. */
export default async function HalamanInvoiceKorporat() {
  const { csrfToken } = await wajibSesi();
  return <DaftarInvoiceKorporat csrfToken={csrfToken} />;
}
