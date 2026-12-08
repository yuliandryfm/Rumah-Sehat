import Link from "next/link";
import { rutePesanan, rutePesertaPesanan } from "../../lib/pesanan/model.ts";

/**
 * Tab detail pesanan (KR-26, CR-051 §6.3): "Ringkasan" dan "Peserta". Tautan biasa dengan `aria-current="page"` pada
 * tab aktif, pola yang sama dengan tab menu Peserta.
 */
export function TabPesanan({ id, aktif }: { readonly id: string; readonly aktif: "ringkasan" | "peserta" }) {
  const tab = (kunci: "ringkasan" | "peserta", label: string, href: string) => (
    <Link href={href} prefetch={false} className="kp-tab" {...(aktif === kunci ? { "aria-current": "page" as const } : {})}>
      {label}
    </Link>
  );
  return (
    <nav className="kp-tab-bar" aria-label="Bagian pesanan">
      {tab("ringkasan", "Ringkasan", rutePesanan(id))}
      {tab("peserta", "Peserta", rutePesertaPesanan(id))}
    </nav>
  );
}
