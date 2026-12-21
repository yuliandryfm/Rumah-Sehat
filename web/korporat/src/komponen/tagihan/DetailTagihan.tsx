"use client";

import { Alert, Badge, Button, DataTable, Icon, PageHeader, Skeleton, TwoLineCell } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { formatRupiah } from "../../lib/katalog/model.ts";
import {
  formatTanggal,
  labelBarisPajak,
  labelPpnPihak,
  labelStatusInvoice,
  rutePesanan,
  teksJumlahPeserta,
} from "../../lib/pesanan/model.ts";
import {
  buatKlienTagihan,
  type BerkasInvoice,
  type DetailInvoice,
  type Gagal,
  type KlienTagihan,
  type RincianInvoice,
} from "../../lib/tagihan/klien.ts";
import { TEKS_BUKAN_FAKTUR_PAJAK, TEKS_LEWAT_JATUH_TEMPO, ruteInvoice } from "../../lib/tagihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { PembayaranInvoice } from "./PembayaranInvoice.tsx";
import { PenerbitInvoice } from "./PenerbitInvoice.tsx";

export interface DetailTagihanProps {
  readonly csrfToken: string;
  /** ID atau nomor invoice dari URL (sudah diperiksa bentuknya; server tetap menjawab 404 untuk yang bukan miliknya). */
  readonly rujukan: string;
  /** Hanya untuk test. */
  readonly klien?: KlienTagihan;
  readonly arahkan?: (url: string) => void;
  readonly simpan?: (berkas: BerkasInvoice) => void;
  readonly bukaHalamanBayar?: (url: string) => void;
  readonly buatKunci?: () => string;
}

/** Menyimpan berkas lewat tautan sementara (`blob:`); URL dilepas ±1 detik kemudian supaya peramban sempat memulai unduhan. */
function simpanBawaan(berkas: BerkasInvoice): void {
  const url = URL.createObjectURL(berkas.isi);
  const a = document.createElement("a");
  a.href = url;
  a.download = berkas.namaBerkas;
  a.rel = "noopener";
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => {
    URL.revokeObjectURL(url);
  }, 1_000);
}

/**
 * Detail invoice dan unduh (brief web korporat KR-28, US-1909 AC1-AC9): nomor, status UP-80 (Terbit yang melewati jatuh
 * tempo tampil "Lewat jatuh tempo" dengan arahan ke Layanan Pelanggan, tanpa sanksi yang dikarang, PT-63), tanggal
 * terbit, jatuh tempo, penerbit (klinik, CR-057 Paket 4A), data perusahaan, rincian harga klinik dan "Biaya platform
 * Ruang Sehat" dengan PPN per pihak tanpa peserta (AB-87), total, keterangan bukan Faktur Pajak, dan rujukan invoice
 * pengganti. Tanpa rekening tujuan (AC7). Invoice lama tanpa salinan penerbit tampil dengan baris paket dan satu baris
 * pajak. Unduh = PDF dari server yang berisi data sama. Invoice perusahaan lain tampil sama persis dengan yang tidak ada
 * (KR-14, US-1909 AC4).
 */
export function DetailTagihan({ csrfToken, rujukan, klien, arahkan, simpan, bukaHalamanBayar, buatKunci }: DetailTagihanProps) {
  const api = useMemo(() => klien ?? buatKlienTagihan(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<DetailInvoice | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [mengunduh, setMengunduh] = useState(false);
  const [galatUnduh, setGalatUnduh] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      setData(null);
      setGalat(null);
      const h = await api.detail(rujukan);
      if (h.ok) setData(h.data);
      else setGalat(h);
    })();
  }, [api, rujukan]);

  const unduh = async (): Promise<void> => {
    if (data === null) return;
    setMengunduh(true);
    setGalatUnduh(null);
    const h = await api.unduh(data.b2b_invoice_id);
    setMengunduh(false);
    if (h.ok) (simpan ?? simpanBawaan)(h.data);
    else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatUnduh(h);
  };

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p className="kp-tautan-kembali">
      <Link href="/tagihan" prefetch={false}>
        Kembali ke daftar tagihan
      </Link>
    </p>
  );

  if (galat?.status === 404) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader title="Data tidak ditemukan" titleId="judul-tidak-ditemukan" description="Halaman atau data ini tidak tersedia untuk akun Anda." />
        {kembali}
      </section>
    );
  }

  if (data === null) {
    return (
      <section aria-labelledby="judul-detail-invoice" className="kp-halaman">
        <PageHeader title="Detail invoice" titleId="judul-detail-invoice" />
        {galat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Invoice tidak dapat dimuat">
            {galat.pesan}
          </Alert>
        )}
        {kembali}
      </section>
    );
  }

  const status = labelStatusInvoice(data.status);
  return (
    <section aria-labelledby="judul-detail-invoice" className="kp-halaman">
      <PageHeader
        title={`Invoice ${data.invoice_number}`}
        titleId="judul-detail-invoice"
        badge={
          <p className="kp-baris-status">
            <span className="rs-sr-only">Status invoice:</span>
            <Badge tone={status.tone}>{status.label}</Badge>
          </p>
        }
        actions={
          <Button variant="primary" onClick={() => void unduh()} loading={mengunduh} loadingLabel="Menyiapkan berkas...">
            <Icon name="download" />
            Unduh invoice (PDF)
          </Button>
        }
      />
      {galatUnduh === null ? null : (
        <Alert variant="danger" title="Invoice tidak dapat diunduh">
          {galatUnduh.pesan}
        </Alert>
      )}
      {data.status === "cancelled" && data.replaced_by !== null && data.replaced_by !== undefined ? (
        <Alert variant="info" title="Invoice ini sudah dibatalkan">
          Invoice ini digantikan oleh <Link href={ruteInvoice(data.replaced_by.b2b_invoice_id)}>{data.replaced_by.invoice_number}</Link>.
        </Alert>
      ) : null}
      {data.status === "cancelled" && (data.replaced_by === null || data.replaced_by === undefined) ? (
        <Alert variant="info" title="Invoice ini sudah dibatalkan">
          Invoice ini tidak perlu dibayar. Pesanannya dibatalkan; lihat <Link href={rutePesanan(data.corporate_order_id)}>pesanan</Link>{" "}
          untuk membuat pesanan pengganti.
        </Alert>
      ) : null}
      {data.status === "overdue" ? (
        <Alert variant="warning" title={TEKS_LEWAT_JATUH_TEMPO.judul}>
          {TEKS_LEWAT_JATUH_TEMPO.isi}
        </Alert>
      ) : null}
      <div className="kp-dua-kolom">
        <div className="kp-kolom">
          <section aria-labelledby="judul-rincian-invoice" className="kp-panel">
            <h2 id="judul-rincian-invoice">Rincian invoice</h2>
            <dl className="kp-profil">
              <dt>Nomor invoice</dt>
              <dd>{data.invoice_number}</dd>
              <dt>Tanggal terbit</dt>
              <dd>{formatTanggal(data.issue_date)}</dd>
              <dt>Jatuh tempo</dt>
              <dd>
                {formatTanggal(data.due_date)} ({String(data.payment_term_days)} hari kalender)
              </dd>
              {data.replaces === null || data.replaces === undefined ? null : (
                <>
                  <dt>Menggantikan invoice</dt>
                  <dd>
                    <Link href={ruteInvoice(data.replaces.b2b_invoice_id)}>{data.replaces.invoice_number}</Link>
                  </dd>
                </>
              )}
              <dt>Pesanan</dt>
              <dd>
                <Link href={rutePesanan(data.corporate_order_id)}>Lihat pesanan</Link>
              </dd>
              <dt>Diterbitkan</dt>
              <dd>{formatWib(data.issued_at)}</dd>
              {/* US-1926 AC4: faktur pajak diterbitkan klinik di luar aplikasi; nomornya dicatat Keuangan Ruang Sehat. */}
              {data.tax_invoice === null || data.tax_invoice === undefined ? null : (
                <>
                  <dt>Nomor faktur pajak klinik</dt>
                  <dd>{data.tax_invoice.tax_invoice_number}</dd>
                  <dt>Tanggal faktur pajak</dt>
                  <dd>{formatTanggal(data.tax_invoice.tax_invoice_date)}</dd>
                </>
              )}
            </dl>
          </section>
          <section aria-labelledby="judul-rincian-tagihan" className="kp-panel">
            <h2 id="judul-rincian-tagihan">Rincian tagihan</h2>
            {data.breakdown === null || data.breakdown === undefined ? (
              <TabelBarisLama data={data} />
            ) : (
              <TabelRincian data={data} rincian={data.breakdown} />
            )}
            <p className="kp-catatan">{TEKS_BUKAN_FAKTUR_PAJAK}</p>
          </section>
        </div>
        <div className="kp-kolom">
          {data.issuer === null || data.issuer === undefined ? null : <PenerbitInvoice penerbit={data.issuer} />}
          <section aria-labelledby="judul-ditagihkan" className="kp-panel">
            <h2 id="judul-ditagihkan">Ditagihkan kepada</h2>
            <dl className="kp-profil">
              <dt>Nama perusahaan</dt>
              <dd>{data.company.legal_name}</dd>
              <dt>NPWP</dt>
              <dd>{data.company.npwp}</dd>
              <dt>Alamat kantor</dt>
              <dd>{data.company.office_address}</dd>
            </dl>
          </section>
          {/* Pembayaran lewat payment gateway (CR-057 Paket 3, US-1921): tidak untuk invoice Dibatalkan, dan tidak untuk invoice
              lewat jatuh tempo karena instruksi tidak boleh melewati jatuh tempo (PB-26, US-1909 AC9; arahan di atas). */}
          {data.status === "cancelled" || data.status === "overdue" ? null : (
            <PembayaranInvoice
              api={api}
              invoiceId={data.b2b_invoice_id}
              galatAkses={setGalat}
              {...(bukaHalamanBayar === undefined ? {} : { bukaHalamanBayar })}
              {...(buatKunci === undefined ? {} : { buatKunci })}
            />
          )}
        </div>
      </div>
    </section>
  );
}

/** Keterangan baris: jumlah ditagih × harga per peserta (tanpa daftar peserta, AB-87). */
const kali = (jumlah: number, harga: number): string => `${teksJumlahPeserta(jumlah)} × ${formatRupiah(harga)}`;

/** Baris ringkasan di kaki tabel dua kolom (uraian, jumlah harga). */
function BarisKaki({ label, nilai, total = false }: { readonly label: string; readonly nilai: number; readonly total?: boolean }) {
  return (
    <tr className={total ? "rs-dt__total" : undefined}>
      <th scope="row">{label}</th>
      <td className="rs-dt__num">{formatRupiah(nilai)}</td>
    </tr>
  );
}

/**
 * Rincian invoice atas nama klinik (US-1909 AC1): harga layanan klinik dan biaya platform per peserta, PPN per pihak yang
 * netral. Dua kolom (uraian dengan keterangan "n orang × harga", lalu jumlah) supaya tetap terbaca utuh di layar ponsel
 * tanpa gulir mendatar.
 */
function TabelRincian({ data, rincian }: { readonly data: DetailInvoice; readonly rincian: RincianInvoice }) {
  const layanan = data.lines[0]?.description ?? null;
  return (
    <DataTable framed={false} caption="Rincian tagihan (harga layanan klinik, biaya platform, dan PPN)">
      <thead>
        <tr>
          <th scope="col">Uraian</th>
          <th scope="col" className="rs-dt__num">
            Jumlah harga
          </th>
        </tr>
      </thead>
      <tbody>
        <tr>
          <td>
            <TwoLineCell
              primary={layanan === null ? "Harga layanan klinik" : `Harga layanan klinik: ${layanan}`}
              secondary={kali(rincian.billed_participants, rincian.partner_unit_price_idr)}
            />
          </td>
          <td className="rs-dt__num">{formatRupiah(rincian.partner_amount_idr)}</td>
        </tr>
        <tr>
          <td>
            <TwoLineCell
              primary="Biaya platform Ruang Sehat"
              secondary={kali(rincian.billed_participants, rincian.platform_fee_unit_idr)}
            />
          </td>
          <td className="rs-dt__num">{formatRupiah(rincian.platform_fee_amount_idr)}</td>
        </tr>
      </tbody>
      <tfoot>
        <BarisKaki label="Subtotal" nilai={data.subtotal_idr} />
        <BarisKaki label={labelPpnPihak("klinik", rincian.partner_tax.status, data.tax_rate_bp)} nilai={rincian.partner_tax.tax_idr} />
        <BarisKaki label={labelPpnPihak("ruang_sehat", rincian.platform_tax.status, data.tax_rate_bp)} nilai={rincian.platform_tax.tax_idr} />
        <BarisKaki label="Total" nilai={data.total_idr} total />
      </tfoot>
    </DataTable>
  );
}

/** Invoice terbit sebelum CR-057 Paket 4A (tanpa salinan penerbit): baris paket dan satu baris pajak seperti saat terbit. */
function TabelBarisLama({ data }: { readonly data: DetailInvoice }) {
  return (
    <DataTable framed={false} caption="Baris invoice (paket, jumlah, dan harga)">
      <thead>
        <tr>
          <th scope="col">Paket</th>
          <th scope="col" className="rs-dt__num">
            Jumlah harga
          </th>
        </tr>
      </thead>
      <tbody>
        {data.lines.map((b) => (
          <tr key={b.line_no}>
            <td>
              <TwoLineCell primary={b.description} secondary={kali(b.quantity, b.unit_price_idr)} />
            </td>
            <td className="rs-dt__num">{formatRupiah(b.amount_idr)}</td>
          </tr>
        ))}
      </tbody>
      <tfoot>
        <BarisKaki label="Subtotal" nilai={data.subtotal_idr} />
        <BarisKaki label={labelBarisPajak(data.tax_treatment, data.tax_rate_bp)} nilai={data.tax_idr} />
        <BarisKaki label="Total" nilai={data.total_idr} total />
      </tfoot>
    </DataTable>
  );
}
