"use client";

import { Alert, Badge, Button, DataTable, Dialog, Icon, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienPesanan, type DetailPesanan as Detail, type Gagal, type KlienPesanan } from "../../lib/pesanan/klien.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import {
  bisaDibatalkan,
  formatJadwal,
  formatTanggal,
  labelBarisPajak,
  labelLokasi,
  labelStatusInvoice,
  labelStatusPesanan,
  nomorPesanan,
  ruteBuatPengganti,
  teksJumlahPeserta,
} from "../../lib/pesanan/model.ts";
import { ruteInvoice } from "../../lib/tagihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { teksPilihanPeserta } from "./PesertaPesanan.tsx";
import { TabPesanan } from "./TabPesanan.tsx";

export interface DetailPesananProps {
  readonly csrfToken: string;
  /** ID pesanan dari URL (tidak dipercaya; server menjawab 404 untuk ID tidak sah, tidak ada, atau milik perusahaan lain). */
  readonly id: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/**
 * Detail pesanan (brief web korporat KR-26, CR-047 Paket 2): status, ringkasan (paket, rekanan, lokasi, jumlah
 * peserta), rincian harga terkunci (CR-047 Paket 3, AB-81), ringkasan invoice yang berlaku (nomor, status UP-80,
 * tanggal terbit, jatuh tempo, total, tautan "Lihat invoice" ke KR-28; CR-047 Paket 5a/5b, US-1909), dan linimasa status. Pesanan perusahaan lain, termasuk dengan mengganti ID di URL, tampil sama persis
 * dengan pesanan yang tidak ada: "Data tidak ditemukan" (KR-14, US-1904 AC3, KU-03). Nomor pesanan, panel
 * "Langkah berikutnya", dan tab invoice/jadwal/rekap belum ada karena data dan halamannya belum ada (TD-351). Tab Peserta
 * (CR-051 P4) menampilkan peserta yang dibekukan saat konfirmasi.
 *
 * Pembatalan (US-1920, CR-051 P6): selama Menunggu pembayaran, panel "Ubah pesanan" berisi tombol "Batalkan pesanan"
 * yang membuka dialog konfirmasi (invoice ikut dibatalkan, tidak dapat dikembalikan). Setelah dibatalkan, status
 * "Dibatalkan" tampil dan tombol "Buat pesanan pengganti" membuka wizard berisi isian pesanan ini (AC2). Penolakan
 * server (sudah dibayar `3133`, status lain `3005`) mengarahkan ke Layanan Pelanggan lalu detail dimuat ulang (AC3, AC4).
 */
/**
 * Panel jadwal pelaksanaan (US-1911 AC1): tampil setelah lunas. Sebelum dijadwalkan, HR diberi tahu bahwa jadwal
 * dikonfirmasi bersama klinik (pihak dan cara konfirmasi PT-63 `[TIDAK DIKETAHUI]`, jadi tanpa janji tenggat); setelah
 * Terjadwal, tanggal dan jam tampil di zona lokasi (AB-40) beserta alamat. Bila Ruang Sehat mengubah jadwal
 * (KEPUTUSAN-1791), jadwal yang tampil adalah jadwal terbaru beserta waktu perubahannya; sebab perubahan tidak tampil.
 */
function JadwalPelaksanaan({ data }: { readonly data: Detail }) {
  const jadwal = data.schedule ?? null;
  if (jadwal === null) {
    if (data.status !== "paid_awaiting_schedule") return null;
    return (
      <section aria-labelledby="judul-jadwal-pesanan" className="kp-panel">
        <h2 id="judul-jadwal-pesanan">Jadwal pelaksanaan</h2>
        <p>
          Invoice sudah lunas. Ruang Sehat sedang mengonfirmasi jadwal pelaksanaan dengan {data.partner_name}. Jadwal
          akan tampil di sini dan di aplikasi peserta setelah ditetapkan.
        </p>
      </section>
    );
  }
  const waktu = formatJadwal(jadwal.starts_at, jadwal.time_zone);
  return (
    <section aria-labelledby="judul-jadwal-pesanan" className="kp-panel">
      <h2 id="judul-jadwal-pesanan">Jadwal pelaksanaan</h2>
      <dl className="kp-profil">
        <dt>Tanggal</dt>
        <dd>{waktu === null ? "-" : waktu.tanggal}</dd>
        <dt>Jam mulai</dt>
        <dd>{waktu === null ? "-" : waktu.jam}</dd>
        <dt>Lokasi</dt>
        <dd>{jadwal.location_address}</dd>
        {jadwal.changed_at === null || jadwal.changed_at === undefined ? null : (
          <>
            <dt>Jadwal diubah</dt>
            <dd>{formatWib(jadwal.changed_at)}</dd>
          </>
        )}
      </dl>
    </section>
  );
}

interface EntriRiwayat {
  readonly kunci: string;
  readonly waktu: string;
  readonly label: string;
  readonly keterangan: string | null;
}

/**
 * Linimasa pesanan: perubahan status digabung dengan perubahan jadwal ("Jadwal diubah" beserta jadwal barunya, netral
 * tanpa sebab; KEPUTUSAN-1791), urut waktu. Waktu sama: status lebih dulu.
 */
function riwayatPesanan(data: Detail): readonly EntriRiwayat[] {
  const status = data.status_history.map((r, i) => ({
    kunci: `s-${String(i)}-${r.status}`,
    waktu: r.changed_at,
    label: labelStatusPesanan(r.status).label,
    keterangan: null,
  }));
  const jadwal = data.schedule_changes.map((c) => {
    const baru = formatJadwal(c.starts_at, c.time_zone);
    return {
      kunci: `j-${String(c.revision)}`,
      waktu: c.changed_at,
      label: "Jadwal diubah",
      keterangan: baru === null ? null : `menjadi ${baru.tanggal}, ${baru.jam}`,
    };
  });
  const ms = (w: string): number => {
    const t = new Date(w).getTime();
    return Number.isNaN(t) ? 0 : t;
  };
  return [...status, ...jadwal].sort((a, b) => ms(a.waktu) - ms(b.waktu));
}

export function DetailPesanan({ csrfToken, id, klien, arahkan }: DetailPesananProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<Detail | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [dialogBatal, setDialogBatal] = useState(false);
  const [membatalkan, setMembatalkan] = useState(false);
  const [galatBatal, setGalatBatal] = useState<Gagal | null>(null);
  const [baruDibatalkan, setBaruDibatalkan] = useState(false);

  const muat = useCallback(async () => {
    const h = await api.detail(id);
    if (h.ok) {
      setData(h.data);
      setGalat(null);
    } else setGalat(h);
  }, [api, id]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const tutupDialog = () => {
    if (!membatalkan) setDialogBatal(false);
  };

  const batalkan = async () => {
    if (membatalkan) return;
    setMembatalkan(true);
    const h = await api.batalkan(id);
    setMembatalkan(false);
    setDialogBatal(false);
    if (h.ok) {
      setData(h.data);
      setGalatBatal(null);
      setBaruDibatalkan(true);
      return;
    }
    if (adalahGalatAkses(h) || h.status === 404) {
      setGalat(h);
      return;
    }
    setGalatBatal(h);
    // Status mungkin sudah berubah (dibayar, atau invoice diganti Keuangan): tampilkan keadaan terbaru.
    await muat();
  };

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p className="kp-tautan-kembali">
      <Link href="/pesanan" prefetch={false}>
        Kembali ke daftar pesanan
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
      <section aria-labelledby="judul-detail-pesanan" className="kp-halaman">
        <PageHeader title="Detail pesanan" titleId="judul-detail-pesanan" />
        {galat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Detail pesanan tidak dapat dimuat">{galat.pesan}</Alert>
        )}
        {kembali}
      </section>
    );
  }

  const status = labelStatusPesanan(data.status);
  const pilihanPeserta = teksPilihanPeserta(data);
  const dibatalkan = data.status === "cancelled";
  const riwayat = riwayatPesanan(data);
  const nomorInvoice = data.invoice?.invoice_number;
  const nomor = nomorPesanan(data);
  return (
    <section aria-labelledby="judul-detail-pesanan" className="kp-halaman">
      <PageHeader
        title={data.service_name}
        titleId="judul-detail-pesanan"
        {...(nomor === null ? {} : { description: <span className="kp-nomor">{`Nomor pesanan ${nomor}`}</span> })}
        badge={
          <p className="kp-baris-status">
            <span className="rs-sr-only">Status pesanan:</span>
            <Badge tone={status.tone}>{status.label}</Badge>
          </p>
        }
      />
      <TabPesanan id={data.corporate_order_id} aktif="ringkasan" />
      {baruDibatalkan && dibatalkan ? (
        <Alert variant="success" title="Pesanan dibatalkan">
          {nomorInvoice === undefined
            ? "Pesanan ini sudah dibatalkan."
            : `Invoice ${nomorInvoice} ikut dibatalkan dan tidak perlu dibayar.`}{" "}
          Buat pesanan pengganti bila Anda masih memerlukan layanan ini.
        </Alert>
      ) : null}
      {data.status === "closed_manually" ? (
        <Alert variant="info" title="Pesanan ditutup oleh tim Ruang Sehat">
          Penyelesaian pesanan ini sudah disepakati dengan tim Ruang Sehat, jadi pesanan tidak akan dijadwalkan atau
          dilaksanakan. Hubungi Layanan Pelanggan Ruang Sehat bila ada pertanyaan.
        </Alert>
      ) : null}
      {galatBatal === null ? null : (
        <Alert variant="danger" title="Pesanan tidak dibatalkan">
          {galatBatal.pesan}
        </Alert>
      )}
      <div className="kp-dua-kolom">
        <div className="kp-kolom">
          <section aria-labelledby="judul-ringkasan-pesanan" className="kp-panel">
            <h2 id="judul-ringkasan-pesanan">Ringkasan</h2>
            <dl className="kp-profil">
              <dt>Layanan</dt>
              <dd>{data.service_name}</dd>
              <dt>Rekanan</dt>
              <dd>{data.partner_name}</dd>
              <dt>Lokasi</dt>
              <dd>{labelLokasi(data.location_kind)}</dd>
              {data.location_kind === "onsite" && data.onsite_address !== null && data.onsite_address !== undefined ? (
                <>
                  <dt>Alamat pelaksanaan</dt>
                  <dd>{data.onsite_address}</dd>
                </>
              ) : null}
              <dt>Jumlah peserta</dt>
              <dd>{teksJumlahPeserta(data.participant_count)}</dd>
              {pilihanPeserta === null ? null : (
                <>
                  <dt>Pilihan peserta</dt>
                  <dd>{pilihanPeserta}</dd>
                </>
              )}
              <dt>Dipesan</dt>
              <dd>{formatWib(data.created_at)}</dd>
            </dl>
          </section>
          <JadwalPelaksanaan data={data} />
          <section aria-labelledby="judul-riwayat-pesanan" className="kp-panel">
            <h2 id="judul-riwayat-pesanan">Riwayat status</h2>
            <ol className="kp-linimasa" aria-label="Riwayat status pesanan">
              {riwayat.map((r, i) => {
                const terakhir = i === riwayat.length - 1;
                return (
                  <li key={r.kunci} {...(terakhir ? { "aria-current": "step" as const } : { "data-selesai": "true" })}>
                    {r.label}
                    {r.keterangan === null ? null : ` ${r.keterangan}`} <span className="kp-kecil">({formatWib(r.waktu)})</span>
                  </li>
                );
              })}
            </ol>
          </section>
        </div>
        {(data.price === null || data.price === undefined) &&
        (data.invoice === null || data.invoice === undefined) &&
        !bisaDibatalkan(data.status) &&
        !dibatalkan ? null : (
          <div className="kp-kolom">
            {data.price === null || data.price === undefined ? null : (
              <section aria-labelledby="judul-rincian-harga" className="kp-panel">
                <h2 id="judul-rincian-harga">Rincian harga</h2>
                <DataTable framed={false} className="kp-rincian" caption={`Harga terkunci saat konfirmasi (${formatWib(data.price.priced_at)})`} captionVisible>
                  <tbody>
                    <tr>
                      <th scope="row">Harga per peserta</th>
                      <td className="rs-dt__num">{formatRupiah(data.price.unit_price_idr)}</td>
                    </tr>
                    <tr>
                      <th scope="row">Jumlah ditagih</th>
                      <td className="rs-dt__num">{teksJumlahPeserta(data.price.billed_participants)}</td>
                    </tr>
                    <tr>
                      <th scope="row">Subtotal</th>
                      <td className="rs-dt__num">{formatRupiah(data.price.subtotal_idr)}</td>
                    </tr>
                    <tr>
                      <th scope="row">{labelBarisPajak(data.price.tax_treatment, data.price.tax_rate_bp)}</th>
                      <td className="rs-dt__num">{formatRupiah(data.price.tax_idr)}</td>
                    </tr>
                    <tr className="rs-dt__total">
                      <th scope="row">Total</th>
                      <td className="rs-dt__num">
                        {formatRupiah(data.price.total_idr)}
                      </td>
                    </tr>
                  </tbody>
                </DataTable>
              </section>
            )}
            {data.invoice === null || data.invoice === undefined ? null : (
              <section aria-labelledby="judul-invoice-pesanan" className="kp-panel">
                <h2 id="judul-invoice-pesanan">Invoice</h2>
                <dl className="kp-profil">
                  <dt>Nomor invoice</dt>
                  <dd>{data.invoice.invoice_number}</dd>
                  <dt>Status invoice</dt>
                  <dd>
                    <Badge tone={labelStatusInvoice(data.invoice.status).tone}>{labelStatusInvoice(data.invoice.status).label}</Badge>
                  </dd>
                  <dt>Tanggal terbit</dt>
                  <dd>{formatTanggal(data.invoice.issue_date)}</dd>
                  <dt>Jatuh tempo</dt>
                  <dd>{formatTanggal(data.invoice.due_date)}</dd>
                  <dt>Total tagihan</dt>
                  <dd>{formatRupiah(data.invoice.total_idr)}</dd>
                </dl>
                <p>
                  <Link className="rs-btn rs-btn--secondary" href={ruteInvoice(data.invoice.b2b_invoice_id)} prefetch={false}>
                    Lihat invoice
                  </Link>
                </p>
              </section>
            )}
            {bisaDibatalkan(data.status) ? (
              <section aria-labelledby="judul-ubah-pesanan" className="kp-panel">
                <h2 id="judul-ubah-pesanan">Ubah pesanan</h2>
                <p>
                  Salah memilih layanan, lokasi, atau peserta? Selama belum dibayar, batalkan pesanan ini lalu buat pesanan
                  pengganti.
                </p>
                <p>
                  <Button
                    variant="secondary"
                    onClick={() => {
                      setGalatBatal(null);
                      setDialogBatal(true);
                    }}
                  >
                    <Icon name="close" />
                    Batalkan pesanan
                  </Button>
                </p>
              </section>
            ) : null}
            {dibatalkan ? (
              <section aria-labelledby="judul-pesanan-pengganti" className="kp-panel">
                <h2 id="judul-pesanan-pengganti">Pesanan pengganti</h2>
                <p>
                  Layanan, lokasi, dan pilihan peserta pesanan ini diisikan sebagai awal dan dapat diubah. Harga dan daftar
                  peserta dihitung ulang, lalu invoice baru terbit.
                </p>
                <p>
                  <Link className="rs-btn rs-btn--primary" href={ruteBuatPengganti(data.corporate_order_id)} prefetch={false}>
                    Buat pesanan pengganti
                  </Link>
                </p>
              </section>
            ) : null}
          </div>
        )}
      </div>
      <Dialog
        open={dialogBatal}
        role="alertdialog"
        title="Batalkan pesanan ini?"
        description={
          nomorInvoice === undefined
            ? "Pesanan tidak dapat dikembalikan setelah dibatalkan."
            : `Invoice ${nomorInvoice} ikut dibatalkan dan pesanan tidak dapat dikembalikan.`
        }
        dismissible={!membatalkan}
        onClose={tutupDialog}
        actions={
          <>
            <Button variant="secondary" onClick={tutupDialog} disabled={membatalkan}>
              Kembali
            </Button>
            <Button variant="destructive" loading={membatalkan} loadingLabel="Membatalkan..." onClick={() => void batalkan()}>
              Batalkan pesanan
            </Button>
          </>
        }
      >
        <p>Setelah dibatalkan, Anda dapat membuat pesanan pengganti dengan isian pesanan ini sebagai awal.</p>
      </Dialog>
    </section>
  );
}
