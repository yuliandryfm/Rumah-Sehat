import { DetailInvoiceKorporat } from "../../../../komponen/invoice/DetailInvoiceKorporat.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail invoice B2B dengan pembayaran (US-1910 AC4). Otorisasi di API Rust. */
export default async function HalamanDetailInvoice({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <DetailInvoiceKorporat csrfToken={csrfToken} invoiceId={idAman(id)} />;
}
