import { Icon } from "@rs/ui";

export interface SyaratPersetujuanProps {
  readonly berkas: boolean;
  readonly afiliasi: boolean;
  /** Tanpa nilai: syarat masa berlaku tidak ditampilkan (antrean tidak memuatnya). */
  readonly berlaku?: boolean;
  /** `ringkas`: baris pendek untuk sel tabel; `lengkap`: dengan keterangan (halaman detail). */
  readonly gaya?: "ringkas" | "lengkap";
}

const SYARAT = [
  { kunci: "berkas", label: "Berkas STR dan SIP", ket: "STR dan SIP sudah diunggah tenaga kesehatan dan dapat dibuka." },
  { kunci: "berlaku", label: "STR dan SIP masih berlaku", ket: "Tanggal berakhir belum lewat (berakhir hari ini masih berlaku)." },
  { kunci: "afiliasi", label: "Konfirmasi klinik dicatat", ket: "Tanggal, cara konfirmasi, dan nama petugas klinik penaung sudah dicatat." },
] as const;

/**
 * Syarat persetujuan tenaga kesehatan (US-203 AC1/AC2, BR-102) sebagai daftar centang bertulisan, pola yang sama
 * dengan syarat tampil rekanan (US-205, design guideline D-C04): terpenuhi atau belum tidak hanya dibedakan warna.
 */
export function SyaratPersetujuan({ berkas, afiliasi, berlaku, gaya = "ringkas" }: SyaratPersetujuanProps) {
  const nilai: Record<string, boolean | undefined> = { berkas, berlaku, afiliasi };
  return (
    <ul className={`bo-syarat bo-syarat--${gaya}`} aria-label="Syarat persetujuan">
      {SYARAT.filter((s) => nilai[s.kunci] !== undefined).map((s) => {
        const ok = nilai[s.kunci] === true;
        return (
          <li key={s.kunci} className={ok ? "bo-syarat--ok" : "bo-syarat--belum"}>
            <Icon name={ok ? "check" : "close"} size={16} />
            <span>
              <span className="bo-syarat__label">{s.label}</span>
              <span className="bo-sr">{ok ? ": terpenuhi" : ": belum"}</span>
              {gaya === "lengkap" ? <span className="bo-syarat__ket">{s.ket}</span> : null}
            </span>
          </li>
        );
      })}
    </ul>
  );
}
