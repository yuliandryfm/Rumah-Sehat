import { Icon } from "@rs/ui";

export interface SyaratTampilProps {
  readonly dokumen: boolean;
  readonly margin: boolean;
  readonly integrasi: boolean;
  /** `ringkas`: tiga baris pendek untuk sel tabel; `lengkap`: dengan keterangan (halaman detail). */
  readonly gaya?: "ringkas" | "lengkap";
}

const SYARAT = [
  { kunci: "dokumen", label: "Dokumen disetujui", ket: "Semua dokumen izin usaha sudah diperiksa dan disetujui Verifikator." },
  { kunci: "margin", label: "Margin diatur", ket: "Margin rekanan atau margin default Ruang Sehat berlaku." },
  { kunci: "integrasi", label: "Integrasi Aktif", ket: "Status integrasi data dengan sistem rekanan Aktif." },
] as const;

/**
 * Tiga syarat rekanan tampil untuk pasien (US-205 AC2, design guideline D-C04): daftar centang bertulisan, sehingga
 * terpenuhi atau belum tidak hanya dibedakan warna (ikon + teks "terpenuhi"/"belum").
 */
export function SyaratTampil({ dokumen, margin, integrasi, gaya = "ringkas" }: SyaratTampilProps) {
  const nilai = { dokumen, margin, integrasi };
  return (
    <ul className={`bo-syarat bo-syarat--${gaya}`} aria-label="Syarat tampil untuk pasien">
      {SYARAT.map((s) => {
        const ok = nilai[s.kunci];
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
