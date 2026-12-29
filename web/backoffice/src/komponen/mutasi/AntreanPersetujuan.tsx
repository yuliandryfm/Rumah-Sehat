"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, Checkbox } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState } from "react";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienMutasi, langkahDitinjau, type Gagal, type ItemPersetujuan, type KlienMutasi } from "../../lib/mutasi/klien.ts";
import { ALASAN_TOLAK, labelAlasan, type KodeTolak } from "../../lib/mutasi/model.ts";
import { formatTanggal, formatWib } from "../../lib/verifikasi/model.ts";
import { PilihAlasan } from "./bersama.tsx";
import { Halaman } from "../Halaman.tsx";
import { useAntrean } from "../PenyediaAntrean.tsx";
import { useFokusPanelDetail } from "../useFokusPanelDetail.ts";
import { PesanGalat } from "../PesanGalat.tsx";

export interface AntreanPersetujuanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienMutasi;
}

function jenis(i: ItemPersetujuan): string {
  const pembalik = i.status === "reversal_pending";
  if (i.kind === "bank_statement_entry") return pembalik ? "Pembalik mutasi" : "Mutasi";
  return pembalik ? "Pembalik alokasi" : "Alokasi";
}

function ringkas(i: ItemPersetujuan): string {
  return i.kind === "bank_statement_entry" ? i.bank_reference : `${i.bank_reference} → ${i.invoice_number ?? "-"}`;
}

/**
 * Antrean persetujuan orang kedua (US-1910 AC6, AC7; KEPUTUSAN-1540, -1545): mutasi, alokasi, dan pembalik yang
 * dicatat satu orang baru berlaku setelah disetujui Keuangan lain atau Super Admin. Catatan sendiri tampil tetapi
 * tidak dapat diputuskan (server menolak `3147`). Menyetujui pencatatan mutasi wajib centang pencocokan rekening koran;
 * menolak wajib alasan. Terlama di atas.
 */
export function AntreanPersetujuan({ csrfToken, klien }: AntreanPersetujuanProps) {
  const api = useMemo(() => klien ?? buatKlienMutasi(csrfToken), [klien, csrfToken]);
  const { muatUlang: muatUlangHitungan } = useAntrean();
  const [item, setItem] = useState<readonly ItemPersetujuan[] | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [aktif, setAktif] = useState<string | null>(null);
  const [cocok, setCocok] = useState(false);
  const [alasan, setAlasan] = useState<KodeTolak | "">("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatCocok, setGalatCocok] = useState<string | undefined>(undefined);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  /**
   * Ketukan staf terakhir pada butir antrean (standar panel detail di ponsel TD-2501/TD-2620): ID butir dan nomor urut
   * ketukan. Panel hanya digulir dan difokus untuk butir yang diketuk staf sendiri: pilihan otomatis saat halaman dibuka,
   * setelah keputusan, atau pengganti butir yang hilang setelah muat ulang konflik tidak menggulir (di ponsel daftar
   * antrean tetap terlihat). Setiap ketukan menggulir lagi, termasuk butir yang sama, karena isi panel tersedia seketika
   * tanpa melewati keadaan memuat.
   */
  const [ketukan, setKetukan] = useState<{ readonly id: string; readonly n: number } | null>(null);

  const muat = useCallback(async (): Promise<void> => {
    const h = await api.persetujuan();
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setItem(h.data);
    setAktif((lama) => (lama !== null && h.data.some((i) => i.id === lama) ? lama : (h.data.find((i) => !i.requested_by_me)?.id ?? null)));
  }, [api]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const pilih = (id: string): void => {
    setAktif(id);
    setKetukan((k) => ({ id, n: (k?.n ?? 0) + 1 }));
    setCocok(false);
    setAlasan("");
    setGalatAlasan(null);
    setGalatCocok(undefined);
    setGalatAksi(null);
  };

  const dipilih = item?.find((i) => i.id === aktif) ?? null;
  const panelRef = useFokusPanelDetail<HTMLDivElement>(ketukan !== null && dipilih?.id === ketukan.id ? `${ketukan.id}#${String(ketukan.n)}` : null);
  const perluCocok = dipilih !== null && dipilih.kind === "bank_statement_entry" && dipilih.status === "pending_approval";

  const putuskan = async (setuju: boolean): Promise<void> => {
    if (dipilih === null || sibuk) return;
    if (!setuju && alasan === "") {
      setGalatAlasan("Pilih alasan menolak.");
      return;
    }
    if (setuju && !cocok) {
      setGalatCocok(perluCocok ? "Centang setelah mencocokkan dengan rekening koran." : "Centang setelah memeriksa invoice tujuan.");
      return;
    }
    // Keputusan terikat pada langkah (status dan versi) yang sedang tampil; server menolak bila sudah berubah.
    const langkah = langkahDitinjau(dipilih);
    if (langkah === null) return;
    setSibuk(true);
    setGalatAksi(null);
    const tolak = alasan === "" ? null : alasan;
    const h =
      dipilih.kind === "bank_statement_entry"
        ? await api.putuskanMutasi(dipilih.id, langkah, setuju, cocok, setuju ? null : tolak)
        : await api.putuskanAlokasi(dipilih.id, langkah, setuju, setuju ? null : tolak);
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      if (h.kode === RC.konflikStatus) {
        // Catatan berubah sejak ditinjau: muat ulang dan minta tinjauan ulang (centang dikosongkan).
        setCocok(false);
        await muat();
      }
      return;
    }
    let pesan = `${jenis(dipilih)} ${ringkas(dipilih)} ${setuju ? "disetujui" : "ditolak"}.`;
    if ("invoice_status" in h.data && setuju && dipilih.status === "pending_approval" && h.data.invoice_status === "paid") {
      pesan += ` Invoice ${dipilih.invoice_number ?? ""} Lunas; pesanan Lunas, menunggu jadwal.`;
    }
    if ("invoice_status" in h.data && setuju && dipilih.status === "reversal_pending" && h.data.invoice_status === "issued") {
      pesan += ` Invoice ${dipilih.invoice_number ?? ""} kembali Terbit.`;
    }
    setInfo(pesan);
    setAktif(null);
    setKetukan(null);
    muatUlangHitungan();
    await muat();
  };

  return (
    <Halaman
      judul="Persetujuan Keuangan"
      bantu={
        <>
          Mutasi, alokasi, dan pembalik yang dicatat satu orang baru berlaku setelah disetujui Keuangan lain atau Super Admin. Penyetuju tidak boleh sama dengan
          pencatat. Periksa terhadap rekening koran sebelum menyetujui. Terlama di atas.
        </>
      }
    >
      {info === null ? null : (
        <Alert variant="success" title="Keputusan tersimpan">
          {info}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Antrean gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat antrean" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Tidak ada yang menunggu persetujuan</h2>
          <p>Catatan baru dari Keuangan lain akan muncul di sini. Catatan Anda sendiri tampil dengan keterangan &quot;perlu Keuangan lain&quot;.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-verif">
          <div className="bo-antre" role="list" aria-label="Menunggu persetujuan">
            {item.map((i) => (
              <div role="listitem" key={i.id}>
                <button
                  type="button"
                  className="bo-antre-item"
                  aria-current={i.id === aktif ? "true" : undefined}
                  aria-label={`${jenis(i)} ${ringkas(i)} ${formatRupiah(i.amount_idr)}${i.requested_by_me ? ", catatan Anda" : ""}`}
                  onClick={() => { pilih(i.id); }}
                >
                  <span className="bo-antre-kepala">
                    <Badge tone="info">{jenis(i)}</Badge>
                    <span className="bo-angka">{formatRupiah(i.amount_idr)}</span>
                  </span>
                  <strong>{ringkas(i)}</strong>
                  <span className="bo-sub">
                    {formatWib(i.requested_at)}
                    {i.requested_by_me ? " · catatan Anda, perlu Keuangan lain" : ""}
                  </span>
                </button>
              </div>
            ))}
          </div>
          {dipilih === null ? (
            <Card>
              <p>Pilih catatan di antrean untuk diperiksa.</p>
            </Card>
          ) : (
            <div ref={panelRef} className="bo-panel">
              <h2>
                Periksa {jenis(dipilih).toLowerCase()} {dipilih.kind === "bank_statement_entry" ? dipilih.bank_reference : formatRupiah(dipilih.amount_idr)}
              </h2>
              <p className="bo-sub">
                Dicatat {formatWib(dipilih.requested_at)}
                {dipilih.requested_by_me ? " oleh Anda" : ""}
                {labelAlasan(dipilih.reason_code) === null ? "" : ` · alasan: ${labelAlasan(dipilih.reason_code) ?? ""}`}
              </p>
              <table className="bo-cocok">
                <caption className="bo-sr">Data untuk dicocokkan</caption>
                <tbody>
                  <tr>
                    <th scope="row">{dipilih.kind === "bank_statement_entry" ? "Referensi bank" : "Dari mutasi"}</th>
                    <td>
                      {dipilih.bank_reference} · {dipilih.payer_name}
                    </td>
                  </tr>
                  <tr>
                    <th scope="row">Tanggal valuta</th>
                    <td>{formatTanggal(dipilih.value_date)}</td>
                  </tr>
                  <tr>
                    <th scope="row">Nominal mutasi</th>
                    <td>{formatRupiah(dipilih.entry_amount_idr)}</td>
                  </tr>
                  {dipilih.kind === "payment_allocation" ? (
                    <>
                      <tr>
                        <th scope="row">Ke invoice</th>
                        <td>
                          {dipilih.invoice_number ?? "-"} · {dipilih.company_legal_name ?? "-"}
                        </td>
                      </tr>
                      <tr>
                        <th scope="row">Nominal alokasi</th>
                        <td>{formatRupiah(dipilih.amount_idr)}</td>
                      </tr>
                    </>
                  ) : null}
                </tbody>
              </table>
              {dipilih.cross_company_acknowledged === true ? (
                <Alert variant="warning" title="Alokasi lintas perusahaan">
                  Pencatat mengonfirmasi bahwa transfer {dipilih.payer_name} memang untuk invoice {dipilih.company_legal_name ?? ""}. Periksa kembali sebelum
                  menyetujui.
                </Alert>
              ) : null}
              <div className="bo-efek">
                <p>
                  <strong>Bila disetujui</strong>
                </p>
                <ul>
                  {dipilih.kind === "bank_statement_entry" && dipilih.status === "pending_approval" ? (
                    <li>Mutasi berlaku dan {formatRupiah(dipilih.amount_idr)} dapat dialokasikan ke invoice.</li>
                  ) : null}
                  {dipilih.kind === "bank_statement_entry" && dipilih.status === "reversal_pending" ? <li>Mutasi dibalik dan tidak dapat dialokasikan lagi.</li> : null}
                  {dipilih.kind === "payment_allocation" && dipilih.status === "pending_approval" ? (
                    <li>Alokasi berlaku. Bila total alokasi berlaku sama dengan total invoice, invoice menjadi Lunas dan pesanan Lunas, menunggu jadwal.</li>
                  ) : null}
                  {dipilih.kind === "payment_allocation" && dipilih.status === "reversal_pending" ? (
                    <li>
                      Alokasi dibalik dan nominalnya kembali menjadi sisa mutasi. Bila invoice sudah Lunas, invoice kembali Terbit dan pesanan kembali Menunggu
                      pembayaran (hanya selama pesanan belum terjadwal).
                    </li>
                  ) : null}
                </ul>
              </div>
              {dipilih.requested_by_me ? (
                <Alert variant="info" title="Catatan Anda">
                  Anda yang mencatat langkah ini, jadi keputusannya perlu Keuangan lain atau Super Admin.
                </Alert>
              ) : (
                <>
                  <Checkbox
                    label={
                      perluCocok
                        ? "Saya sudah mencocokkan rekening tujuan, tanggal valuta, referensi, dan nominal dengan rekening koran, bukan dengan bukti kiriman perusahaan."
                        : "Saya sudah memeriksa catatan ini, termasuk invoice tujuannya."
                    }
                    checked={cocok}
                    {...(galatCocok === undefined ? {} : { error: galatCocok })}
                    onChange={(e) => {
                      setCocok(e.target.checked);
                      setGalatCocok(undefined);
                    }}
                  />
                  <PilihAlasan
                    label="Alasan menolak (wajib bila menolak)"
                    nilai={alasan}
                    pilihan={ALASAN_TOLAK}
                    galat={galatAlasan}
                    onUbah={(k) => {
                      setAlasan(k);
                      setGalatAlasan(null);
                    }}
                  />
                  {galatAksi === null ? null : (
                    <Alert variant="danger" title="Keputusan tidak tersimpan">
                      <PesanGalat galat={galatAksi} />
                    </Alert>
                  )}
                  <div className="bo-tombol-baris">
                    <Button variant="secondary" loading={sibuk} onClick={() => void putuskan(false)}>
                      Tolak
                    </Button>
                    <Button loading={sibuk} onClick={() => void putuskan(true)}>
                      Setujui
                    </Button>
                  </div>
                </>
              )}
            </div>
          )}
        </div>
      )}
    </Halaman>
  );
}
