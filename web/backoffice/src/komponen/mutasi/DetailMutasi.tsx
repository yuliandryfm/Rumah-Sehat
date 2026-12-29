"use client";

import { Alert, Button, Card, Icon, StatTile, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { labelStatusInvoice } from "../../lib/invoice/model.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienMutasi, type Alokasi, type DetailMutasi as Detail, type Gagal, type KlienMutasi } from "../../lib/mutasi/klien.ts";
import { ALASAN_BALIK, judulLangkah, labelAlasan, labelStatusCatatan, type KodeBalik } from "../../lib/mutasi/model.ts";
import { formatTanggal, formatWib } from "../../lib/verifikasi/model.ts";
import { KonfirmasiAksi } from "../pemulihan/KonfirmasiAksi.tsx";
import { Penanda, PenandaMutasi, PilihAlasan } from "./bersama.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailMutasiProps {
  readonly csrfToken: string;
  readonly entryId: string;
  /** Baru saja dicatat (tampilkan pemberitahuan). */
  readonly baru?: boolean;
  /** Hanya untuk test. */
  readonly klien?: KlienMutasi;
  /** Hanya untuk test: pembuka URL bukti (bawaan: tab baru). */
  readonly bukaUrl?: (url: string) => void;
}

type Pembalik = { readonly jenis: "mutasi" } | { readonly jenis: "alokasi"; readonly a: Alokasi };

/**
 * Detail mutasi (US-1910 AC1a, AC5, AC8): ringkasan nominal, alokasi, riwayat, data rekening koran, dan bukti transfer
 * (URL berumur pendek, E-05 dicatat server). Pembalik mutasi hanya bila tidak ada alokasi hidup; pembalik alokasi
 * invoice Lunas hanya selama pesanan "Lunas, menunggu jadwal" (Q3 = A; server memutuskan, `3144`). Nama petugas tidak
 * ditampilkan (TD-562): riwayat menandai langkah "oleh Anda".
 */
export function DetailMutasi({ csrfToken, entryId, baru = false, klien, bukaUrl }: DetailMutasiProps) {
  const api = useMemo(() => klien ?? buatKlienMutasi(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<Detail | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pembalik, setPembalik] = useState<Pembalik | null>(null);
  const [alasan, setAlasan] = useState<KodeBalik | "">("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(baru ? "Mutasi tersimpan dan menunggu persetujuan Keuangan lain atau Super Admin." : null);
  const [sibuk, setSibuk] = useState(false);
  const pemicu = useRef<HTMLButtonElement | null>(null);

  const muat = useCallback(async (): Promise<void> => {
    const h = await api.detail(entryId);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setD(h.data);
  }, [api, entryId]);

  useEffect(() => {
    void muat();
  }, [muat]);

  if (galat !== null && galat.status === 404) {
    return (
      <Halaman judul="Mutasi tidak ditemukan">
        <p>Mutasi ini tidak ada atau tidak tersedia untuk akun Anda.</p>
        <Link className="rs-btn rs-btn--primary" href="/mutasi-bank" prefetch={false}>
          Kembali ke daftar mutasi
        </Link>
      </Halaman>
    );
  }
  if (d === null) {
    return galat === null ? (
      <Card loading aria-label="Memuat mutasi" />
    ) : (
      <Alert variant="danger" title="Mutasi gagal dimuat">
        <PesanGalat galat={galat} />
      </Alert>
    );
  }
  const m = d.entry;
  const hidup = d.allocations.filter((a) => a.status === "pending_approval" || a.status === "effective" || a.status === "reversal_pending");
  const berlaku = m.status === "effective";
  const bolehBalikMutasi = berlaku && hidup.length === 0;

  const buka = (p: Pembalik, tombol: HTMLButtonElement): void => {
    pemicu.current = tombol;
    setPembalik(p);
    setAlasan("");
    setGalatAlasan(null);
    setGalatAksi(null);
    setInfo(null);
  };
  const tutup = (): void => {
    setPembalik(null);
    pemicu.current?.focus();
  };
  const kirimPembalik = async (): Promise<void> => {
    if (pembalik === null || sibuk) return;
    if (alasan === "") {
      setGalatAlasan("Pilih alasan pembalik.");
      return;
    }
    setSibuk(true);
    const h = pembalik.jenis === "mutasi" ? await api.balikMutasi(m.bank_statement_entry_id, alasan) : await api.balikAlokasi(pembalik.a.b2b_payment_allocation_id, alasan);
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    setInfo("Pembalik tercatat dan menunggu persetujuan Keuangan lain atau Super Admin.");
    setPembalik(null);
    await muat();
  };
  const bukaBukti = async (): Promise<void> => {
    const h = await api.bukaBukti(m.bank_statement_entry_id);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    if (bukaUrl !== undefined) bukaUrl(h.data.url);
    else window.open(h.data.url, "_blank", "noopener,noreferrer");
  };

  return (
    <Halaman
      judul={m.bank_reference}
      remah={
        <>
          <Link href="/mutasi-bank" prefetch={false}>
            Mutasi bank
          </Link>
          <Icon name="chevron_right" size={16} />
          <span>{m.bank_reference}</span>
        </>
      }
      {...(berlaku
        ? {
            samping: (
              <div className="bo-aksi">
                <Button
                  variant="secondary"
                  disabled={!bolehBalikMutasi}
                  onClick={(e) => {
                    buka({ jenis: "mutasi" }, e.currentTarget);
                  }}
                >
                  Balik mutasi
                </Button>
                {m.unallocated_idr > 0 ? (
                  <Link
                    className="rs-btn rs-btn--primary"
                    href={`/mutasi-bank/${m.bank_statement_entry_id}/alokasi`}
                    prefetch={false}
                  >
                    {m.allocated_idr > 0 ? "Alokasikan sisa" : "Alokasikan"}
                  </Link>
                ) : null}
              </div>
            ),
          }
        : {})}
      bantu={
        <>
          Transfer {m.payer_name}, tanggal valuta {formatTanggal(m.value_date)}.
          {berlaku && !bolehBalikMutasi ? " Balik mutasi tersedia setelah semua alokasinya dibalik." : ""}
        </>
      }
    >
      <PenandaMutasi m={m} />
      {info === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {info}
        </Alert>
      )}
      {galatAksi !== null && pembalik === null ? (
        <Alert variant="danger" title="Permintaan tidak dapat diproses">
          <PesanGalat galat={galatAksi} />
        </Alert>
      ) : null}
      <div className="bo-ringkas">
        <StatTile label="Nominal mutasi" value={formatRupiah(m.amount_idr)} />
        <StatTile label="Teralokasi" value={formatRupiah(m.allocated_idr)} detail={`${String(hidup.length)} alokasi hidup`} />
        <StatTile label="Sisa belum dialokasikan" value={berlaku ? formatRupiah(m.unallocated_idr) : "—"} />
      </div>
      {m.status === "pending_approval" ? (
        <Alert variant="warning" title="Menunggu persetujuan">
          Mutasi belum berlaku dan belum dapat dialokasikan sampai disetujui Keuangan lain atau Super Admin.
        </Alert>
      ) : null}
      {m.status === "reversed" ? (
        <Alert variant="info" title="Mutasi ini sudah dibalik">
          Data asli tetap tersimpan untuk audit; mutasi ini tidak dapat dialokasikan lagi.
        </Alert>
      ) : null}
      {berlaku && m.allocation_state === "needs_follow_up" ? (
        <Alert variant="warning" title={`Perlu tindak lanjut: sisa ${formatRupiah(m.unallocated_idr)}`}>
          Sisa transfer tetap tercatat di mutasi ini sampai dialokasikan ke invoice lain atau mutasinya dibalik. Penanganan kelebihan bayar belum diputuskan
          (PT-63).
        </Alert>
      ) : null}
      {pembalik === null ? null : (
        <KonfirmasiAksi
          judul={
            pembalik.jenis === "mutasi"
              ? `Balik mutasi ${m.bank_reference}`
              : `Balik alokasi ${formatRupiah(pembalik.a.amount_idr)} ke ${pembalik.a.invoice_number}`
          }
          labelAksi="Kirim pembalik untuk persetujuan"
          sibuk={sibuk}
          onBatal={tutup}
          onKirim={() => void kirimPembalik()}
        >
          <p>
            Catatan asal tetap tersimpan. Yang dicatat adalah pembalik, berlaku setelah disetujui Keuangan lain atau Super Admin.
            {pembalik.jenis === "alokasi" ? ` Setelah berlaku, ${formatRupiah(pembalik.a.amount_idr)} kembali menjadi sisa mutasi.` : ""}
          </p>
          {pembalik.jenis === "alokasi" && pembalik.a.invoice_status === "paid" ? (
            <Alert variant="warning" title="Invoice ini sudah Lunas">
              Bila disetujui, invoice kembali Terbit dan pesanan kembali Menunggu pembayaran. Pembalik hanya dapat dilakukan selama pesanan masih Lunas, menunggu
              jadwal; setelah terjadwal atau selesai, pembalik ditolak.
            </Alert>
          ) : null}
          <PilihAlasan
            label="Alasan pembalik"
            nilai={alasan}
            pilihan={pembalik.jenis === "mutasi" ? ALASAN_BALIK.filter((a) => a.untukMutasi) : ALASAN_BALIK}
            galat={galatAlasan}
            onUbah={(k) => {
              setAlasan(k);
              setGalatAlasan(null);
            }}
          />
          {galatAksi === null ? null : (
            <Alert variant="danger" title="Pembalik tidak dapat dikirim">
              <PesanGalat galat={galatAksi} />
            </Alert>
          )}
        </KonfirmasiAksi>
      )}
      <div className="bo-dua">
        <div className="bo-panel">
          <h2>Alokasi</h2>
          {d.allocations.length === 0 ? (
            <p className="bo-sub">Belum ada alokasi.</p>
          ) : (
            <div className="bo-tabel-bungkus">
              <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah">
                <caption className="bo-sr">Alokasi mutasi</caption>
                <thead>
                  <tr>
                    <th scope="col">Invoice</th>
                    <th scope="col" className="bo-kanan rs-kol-lebar">
                      Nominal
                    </th>
                    <th scope="col">Status</th>
                    <th scope="col">Aksi</th>
                  </tr>
                </thead>
                <tbody>
                  {d.allocations.map((a) => (
                    <tr key={a.b2b_payment_allocation_id}>
                      <th scope="row" className="rs-sel-utama">
                        <Link href={`/invoice-korporat/${a.b2b_invoice_id}`} prefetch={false}>
                          {a.invoice_number}
                        </Link>
                        <span className="bo-sub">{a.company_legal_name}</span>
                        <RingkasPonsel butir={[{ label: "Nominal", nilai: <span className="bo-angka">{formatRupiah(a.amount_idr)}</span> }]} />
                      </th>
                      <td className="bo-kanan bo-angka rs-kol-lebar">{formatRupiah(a.amount_idr)}</td>
                      <td className="rs-sel-status">
                        <Penanda label={[labelStatusCatatan(a.status)]} />
                        <span className="bo-sub">Invoice {labelStatusInvoice(a.invoice_status).label}</span>
                        {a.cross_company_acknowledged ? <span className="bo-sub">Lintas perusahaan, dikonfirmasi</span> : null}
                      </td>
                      <td className={a.status === "effective" ? "rs-sel-aksi" : "rs-sel-aksi rs-kol-lebar"}>
                        {a.status === "effective" ? (
                          <Button variant="secondary" aria-label={`Balik alokasi ke ${a.invoice_number}`} onClick={(e) => { buka({ jenis: "alokasi", a }, e.currentTarget); }}>
                            Balik alokasi
                          </Button>
                        ) : (
                          "-"
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
          <h3>Riwayat mutasi</h3>
          <ul className="bo-riwayat">
            {[...d.history].reverse().map((l) => (
              <li
                key={l.version}
                className={l.to_status === "pending_approval" || l.to_status === "reversal_pending" ? "bo-riwayat--tunggu" : l.to_status === "effective" ? undefined : "bo-riwayat--batal"}
              >
                <div>
                  <strong>{judulLangkah("Mutasi", l.from_status, l.to_status)}</strong>
                  {l.by_me ? " · oleh Anda" : ""}
                  <span className="bo-sub">
                    {formatWib(l.at)}
                    {labelAlasan(l.reason_code) === null ? "" : ` · alasan: ${labelAlasan(l.reason_code) ?? ""}`}
                  </span>
                </div>
              </li>
            ))}
          </ul>
        </div>
        <div className="bo-panel">
          <h2>Data rekening koran</h2>
          <dl className="bo-dl">
            <dt>Rekening tujuan</dt>
            <dd>
              {m.destination_bank_name} •••• {m.destination_account_last4}
            </dd>
            <dt>Tanggal valuta</dt>
            <dd>{formatTanggal(m.value_date)}</dd>
            <dt>Referensi bank</dt>
            <dd>{m.bank_reference}</dd>
            <dt>Nominal</dt>
            <dd className="bo-angka">{formatRupiah(m.amount_idr)}</dd>
            <dt>Pengirim</dt>
            <dd>
              {m.payer_name}
              <span className="bo-sub">Rek. •••• {m.payer_account_last4}</span>
            </dd>
            <dt>Berita transfer</dt>
            <dd>{m.transfer_note ?? "-"}</dd>
            <dt>Dicatat</dt>
            <dd>
              {formatWib(m.recorded_at)}
              {m.recorded_by_me ? " · oleh Anda" : ""}
            </dd>
          </dl>
          <hr className="bo-garis" />
          <div className="bo-judul-baris">
            <strong>Bukti transfer</strong>
            <Button variant="secondary" onClick={() => void bukaBukti()}>
              Buka bukti
            </Button>
          </div>
          <p className="rs-field__hint">Tautan berlaku singkat dan hanya untuk Keuangan. Setiap pembukaan tercatat di audit trail.</p>
        </div>
      </div>
    </Halaman>
  );
}
