import Link from "next/link";
import { ruteKehadiranPesanan, rutePesanan, rutePesertaPesanan } from "../../lib/pesanan/model.ts";

type Bagian = "ringkasan" | "peserta" | "kehadiran";

/**
 * Tab detail pesanan (KR-26, CR-051 §6.3): "Ringkasan", "Peserta", dan "Kehadiran" (US-1912). Tautan biasa dengan
 * `aria-current="page"` pada tab aktif, pola yang sama dengan tab menu Peserta.
 */
export function TabPesanan({ id, aktif }: { readonly id: string; readonly aktif: Bagian }) {
  const tab = (kunci: Bagian, label: string, href: string) => (
    <Link href={href} prefetch={false} className="kp-tab" {...(aktif === kunci ? { "aria-current": "page" as const } : {})}>
      {label}
    </Link>
  );
  return (
    <nav className="kp-tab-bar" aria-label="Bagian pesanan">
      {tab("ringkasan", "Ringkasan", rutePesanan(id))}
      {tab("peserta", "Peserta", rutePesertaPesanan(id))}
      {tab("kehadiran", "Kehadiran", ruteKehadiranPesanan(id))}
    </nav>
  );
}
