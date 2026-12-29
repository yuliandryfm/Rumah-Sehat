"use client";

import { Alert, Badge, Button, Card, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { buatKlienInvoice, type AlasanBatal, type Gagal, type InvoiceKorporat, type KlienInvoice, type SaringanStatusInvoice } from "../../lib/invoice/klien.ts";
import { ALASAN_BATAL, dapatDiganti, labelStatusInvoice } from "../../lib/invoice/model.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { formatTanggal } from "../../lib/verifikasi/model.ts";
import { KonfirmasiAksi } from "../pemulihan/KonfirmasiAksi.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarInvoiceKorporatProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienInvoice;
  /** Saringan status dari `?status` (mis. `overdue` dari kartu Beranda Keuangan); kosong = semua status. */
  readonly status?: SaringanStatusInvoice;
}

/**
 * Invoice B2B untuk Keuangan (CR-047 Paket 5b, TD-441; US-1909 AC2, AC5): semua perusahaan, terbaru dulu, dengan status
 * UP-80 (Terbit yang melewati jatuh tempo tampil "Lewat jatuh tempo"). Invoice Terbit atau Lewat jatuh tempo dapat
 * dibatalkan dan diganti dalam satu langkah dengan kode alasan (KEPUTUSAN-1326; label DRAF, TD-472): invoice lama tetap
 * tersimpan berstatus Dibatalkan, pengganti merujuknya, nominal dari harga terkunci yang sama. NPWP, alamat, dan
 * rekening tidak tampil di daftar. Otorisasi (hanya Keuangan) tetap di API Rust.
 */
export function DaftarInvoiceKorporat({ csrfToken, klien, status }: DaftarInvoiceKorporatProps) {
  const api = useMemo(() => klien ?? buatKlienInvoice(csrfToken), [klien, csrfToken]);
  const idAlasan = useId();
  const [item, setItem] = useState<readonly InvoiceKorporat[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pilihan, setPilihan] = useState<InvoiceKorporat | null>(null);
  const [alasan, setAlasan] = useState<AlasanBatal | "">("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const pemicu = useRef<HTMLButtonElement | null>(null);
  /**
   * Token muat (TD-596, pola AntreanPemulihan): setiap pemuatan halaman pertama (saringan `status` berganti, muat ulang
   * sesudah penggantian) menaikkan nomor; "Muat lebih banyak" memakai nomor yang berlaku. Jawaban yang datang sesudah
   * nomor berganti dibuang, jadi daftar saringan lama tidak menimpa daftar saringan baru.
   */
  const urutan = useRef(0);

  const muat = useCallback(
    async (cursor?: string): Promise<void> => {
      const nomor = cursor === undefined ? ++urutan.current : urutan.current;
      const h = await api.daftar(cursor, status);
      if (nomor !== urutan.current) return;
      if (!h.ok) {
        setGalat(h);
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === undefined ? h.data.items : [...(lama ?? []), ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api, status],
  );

  useEffect(() => {
    // Saringan berganti: daftar lama tidak tampil di bawah label saringan baru selama memuat.
    setItem(null);
    setBerikut(null);
    setGalat(null);
    void muat();
  }, [muat]);

  const buka = (i: InvoiceKorporat, tombol: HTMLButtonElement): void => {
    pemicu.current = tombol;
    setPilihan(i);
    setAlasan("");
    setGalatAlasan(null);
    setGalatAksi(null);
    setInfo(null);
  };

  const tutup = (): void => {
    setPilihan(null);
    pemicu.current?.focus();
  };

  const kirim = async (): Promise<void> => {
    if (pilihan === null || sibuk) return;
    if (alasan === "") {
      setGalatAlasan("Pilih alasan pembatalan.");
      return;
    }
    setSibuk(true);
    setGalatAksi(null);
    const h = await api.ganti(pilihan.b2b_invoice_id, alasan);
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    setInfo(`Invoice ${pilihan.invoice_number} dibatalkan. Invoice pengganti ${h.data.invoice_number} terbit dan dikirim ke HR perusahaan.`);
    setPilihan(null);
    await muat();
  };

  return (
    <Halaman
      judul="Invoice korporat"
      bantu={
        <>
          Invoice B2B semua perusahaan, terbaru di atas. Koreksi invoice berupa pembatalan dan invoice pengganti; invoice lama tetap tersimpan berstatus
          Dibatalkan. Kolom Dibayar hanya menghitung alokasi yang sudah disetujui; invoice dengan alokasi tidak dapat dibatalkan sebelum alokasinya dibalik.
          Tanggal dalam WIB.
        </>
      }
    >
      {status === undefined ? null : (
        <p className="bo-bantu" role="status">
          Disaring menurut status: <b>{labelStatusInvoice(status).label}</b>.{" "}
          <Link href="/invoice-korporat" prefetch={false}>
            Tampilkan semua status
          </Link>
        </p>
      )}
      {info === null ? null : (
        <Alert variant="success" title="Invoice pengganti terbit">
          {info}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar invoice gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {pilihan === null ? null : (
        <KonfirmasiAksi
          judul={`Batalkan invoice ${pilihan.invoice_number} dan terbitkan pengganti`}
          labelAksi="Batalkan dan terbitkan pengganti"
          sibuk={sibuk}
          onBatal={tutup}
          onKirim={() => void kirim()}
        >
          <p>
            {pilihan.company_legal_name}: {pilihan.service_name}, {formatRupiah(pilihan.total_idr)}. Nominal pengganti sama dengan harga terkunci pesanan; data
            perusahaan dan rekening tujuan disalin ulang saat ini, jatuh tempo dihitung dari tanggal terbit pengganti.
          </p>
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={idAlasan}>
              Alasan pembatalan
            </label>
            <select
              id={idAlasan}
              className="rs-field__input"
              value={alasan}
              aria-invalid={galatAlasan === null ? undefined : true}
              {...(galatAlasan === null ? {} : { "aria-describedby": `${idAlasan}-galat` })}
              onChange={(e) => {
                setAlasan(e.target.value as AlasanBatal | "");
                setGalatAlasan(null);
              }}
            >
              <option value="">Pilih alasan</option>
              {ALASAN_BATAL.map((a) => (
                <option key={a.kode} value={a.kode}>
                  {a.label}
                </option>
              ))}
            </select>
            {galatAlasan === null ? null : (
              <p className="rs-field__error" id={`${idAlasan}-galat`}>
                {galatAlasan}
              </p>
            )}
          </div>
          {galatAksi === null ? null : (
            <Alert variant="danger" title="Invoice tidak dapat diganti">
              <PesanGalat galat={galatAksi} />
            </Alert>
          )}
        </KonfirmasiAksi>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat invoice" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>{status === undefined ? "Belum ada invoice" : "Tidak ada invoice dengan status ini"}</h2>
          <p>{status === undefined ? "Invoice terbit saat HR perusahaan mengonfirmasi pesanan." : "Tidak ada invoice yang cocok dengan saringan status."}</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah">
            <caption className="bo-sr">Invoice B2B semua perusahaan</caption>
            <thead>
              <tr>
                <th scope="col">Nomor invoice</th>
                <th scope="col" className="rs-kol-lebar">
                  Perusahaan
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Paket
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Terbit
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Jatuh tempo
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Total
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Dibayar
                </th>
                <th scope="col">Status</th>
                <th scope="col">Aksi</th>
              </tr>
            </thead>
            <tbody>
              {item.map((i) => {
                const s = labelStatusInvoice(i.status);
                return (
                  <tr key={i.b2b_invoice_id}>
                    <th scope="row" className="rs-sel-utama">
                      <Link href={`/invoice-korporat/${i.b2b_invoice_id}`} prefetch={false}>
                        {i.invoice_number}
                      </Link>
                      {i.replaces_invoice_number === null || i.replaces_invoice_number === undefined ? null : (
                        <span className="bo-kecil"> (pengganti {i.replaces_invoice_number})</span>
                      )}
                      <RingkasPonsel
                        butir={[
                          { label: "Perusahaan", nilai: i.company_legal_name, penuh: true },
                          { label: "Paket", nilai: i.service_name, penuh: true },
                          { label: "Terbit", nilai: formatTanggal(i.issue_date) },
                          { label: "Jatuh tempo", nilai: formatTanggal(i.due_date) },
                          { label: "Total", nilai: <span className="bo-angka">{formatRupiah(i.total_idr)}</span> },
                          {
                            label: "Dibayar",
                            nilai: (
                              <span className="bo-angka">
                                {formatRupiah(i.paid_idr)}
                                {i.pending_idr > 0 ? ` (menunggu: ${formatRupiah(i.pending_idr)})` : ""}
                              </span>
                            ),
                          },
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">{i.company_legal_name}</td>
                    <td className="rs-kol-lebar">{i.service_name}</td>
                    <td className="rs-kol-lebar">{formatTanggal(i.issue_date)}</td>
                    <td className="rs-kol-lebar">{formatTanggal(i.due_date)}</td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">{formatRupiah(i.total_idr)}</td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">
                      {formatRupiah(i.paid_idr)}
                      {i.pending_idr > 0 ? <span className="bo-sub">menunggu: {formatRupiah(i.pending_idr)}</span> : null}
                    </td>
                    <td className="rs-sel-status">
                      <div className="bo-penanda">
                        <Badge tone={s.tone}>{s.label}</Badge>
                        {i.status !== "paid" && i.status !== "cancelled" && i.paid_idr > 0 ? <Badge tone="warning">Dibayar sebagian</Badge> : null}
                      </div>
                    </td>
                    <td className={dapatDiganti(i.status) && i.paid_idr === 0 && i.pending_idr === 0 ? "rs-sel-aksi" : "rs-sel-aksi rs-kol-lebar"}>
                      {dapatDiganti(i.status) && i.paid_idr === 0 && i.pending_idr === 0 ? (
                        <Button
                          variant="secondary"
                          aria-label={`Batalkan dan ganti invoice ${i.invoice_number}`}
                          onClick={(e) => {
                            buka(i, e.currentTarget);
                          }}
                        >
                          Batalkan dan ganti
                        </Button>
                      ) : (
                        "-"
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {berikut === null ? null : (
            <Button variant="secondary" onClick={() => void muat(berikut)}>
              Muat lebih banyak
            </Button>
          )}
        </div>
      )}
    </Halaman>
  );
}
