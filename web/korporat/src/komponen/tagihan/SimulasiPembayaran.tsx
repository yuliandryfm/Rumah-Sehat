"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useRef, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienTagihan, type Gagal, type HasilSimulasi, type KlienTagihan, type SimulasiBayar } from "../../lib/tagihan/klien.ts";
import { ruteInvoice } from "../../lib/tagihan/model.ts";
import { jenisMetode } from "../../lib/tagihan/simulasi.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { KartuSimulasi } from "./KartuSimulasi.tsx";
import { QrisSimulasi, VaSimulasi } from "./PanelMetodeSimulasi.tsx";
import { labelStatusBayar } from "./PembayaranInvoice.tsx";

export interface SimulasiPembayaranProps {
  readonly csrfToken: string;
  /** Referensi pembayaran `KP-` dari URL (sudah diperiksa bentuknya). */
  readonly referensi: string;
  /** Hanya untuk test. */
  readonly klien?: KlienTagihan;
  readonly arahkan?: (url: string) => void;
}

const PILIHAN: readonly { hasil: HasilSimulasi; label: string; varian: "primary" | "secondary" | "destructive" }[] = [
  { hasil: "paid", label: "Simulasikan pembayaran berhasil", varian: "primary" },
  { hasil: "failed", label: "Simulasikan pembayaran gagal", varian: "secondary" },
  { hasil: "expired", label: "Simulasikan batas waktu habis", varian: "secondary" },
];

/** Pesan hasil per kode; isi galat mentah tidak pernah ditampilkan. */
const PESAN_KODE: Readonly<Record<string, string>> = {
  [RC.konflikStatus]: "Pembayaran ini tidak lagi menunggu (sudah dibayar, gagal, atau kedaluwarsa). Kembali ke invoice untuk melihat statusnya.",
  [RC.gatewayTimeout]: "Pemeriksaan status pembayaran tidak menjawab tepat waktu. Coba lagi.",
  [RC.gatewayGagal]: "Pemeriksaan status pembayaran gagal. Coba lagi nanti.",
};

/**
 * Halaman bayar DOKU tiruan untuk demo (KEPUTUSAN-1773, CR-057 Paket 3). Berlabel SIMULASI di judul, penanda, dan setiap
 * tombol: tidak ada uang yang berpindah. Pilihan hasil dijalankan server lewat notifikasi bertanda tangan dan cek status
 * yang sama dengan payment gateway sungguhan, jadi invoice hanya Lunas bila pembayaran berhasil terkonfirmasi. Di luar
 * mode simulasi server menjawab 404 sehingga halaman tampil "Data tidak ditemukan".
 *
 * Tampilan mengikuti metode percobaan ([USER] Telegram 2026-12-18): QRIS = QR statis berisi teks demo; virtual account
 * = nomor VA tiruan, tombol salin, dan langkah bayar umum; kartu kredit = formulir kartu yang hanya diperiksa di
 * peramban (tidak pernah dikirim ke server), lalu pilihan hasil. Panel metode hanya tampil selama menunggu pembayaran.
 */
export function SimulasiPembayaran({ csrfToken, referensi, klien, arahkan }: SimulasiPembayaranProps) {
  const api = useMemo(() => klien ?? buatKlienTagihan(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<SimulasiBayar | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memproses, setMemproses] = useState<HasilSimulasi | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  /** Kartu SIMULASI sudah lolos cek format; hanya penanda, data kartu tidak pernah naik ke komponen ini. */
  const [kartuDiterima, setKartuDiterima] = useState(false);
  const judulHasil = useRef<HTMLHeadingElement>(null);

  // Formulir kartu dilepas setelah lolos; fokus dipindah ke pilihan hasil supaya tidak jatuh ke awal halaman.
  useEffect(() => {
    if (kartuDiterima) judulHasil.current?.focus();
  }, [kartuDiterima]);

  useEffect(() => {
    void (async () => {
      setData(null);
      setGalat(null);
      setKartuDiterima(false);
      const h = await api.simulasi(referensi);
      if (h.ok) setData(h.data);
      else setGalat(h);
    })();
  }, [api, referensi]);

  const jalankan = async (hasil: HasilSimulasi): Promise<void> => {
    setMemproses(hasil);
    setGalatAksi(null);
    const h = await api.hasilSimulasi(referensi, hasil);
    setMemproses(null);
    if (h.ok) setData(h.data);
    else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatAksi(h);
  };

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembaliDaftar = (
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
        {kembaliDaftar}
      </section>
    );
  }

  const penanda = (
    <Alert variant="warning" title="SIMULASI: bukan halaman pembayaran sungguhan">
      Halaman ini hanya untuk demo. Tidak ada uang yang berpindah. Pilih hasil pembayaran untuk melihat bagaimana invoice diperbarui.
    </Alert>
  );

  if (data === null) {
    return (
      <section aria-labelledby="judul-simulasi" className="kp-halaman">
        <PageHeader title="Simulasi pembayaran" titleId="judul-simulasi" />
        {penanda}
        {galat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Rincian pembayaran tidak dapat dimuat">
            {galat.pesan}
          </Alert>
        )}
        {kembaliDaftar}
      </section>
    );
  }

  const p = data.attempt;
  const menunggu = p.status === "instruction_issued";
  const jenis = jenisMetode(p.method_code);
  const nominal = { jumlahIdr: p.amount_idr, batas: p.expires_at };
  const panelMetode = !menunggu ? null : jenis === "qris" ? (
    <QrisSimulasi {...nominal} namaMetode={data.method_display_name} />
  ) : jenis === "va" ? (
    <VaSimulasi {...nominal} namaMetode={data.method_display_name} referensi={data.gateway_order_ref} />
  ) : jenis === "kartu" && !kartuDiterima ? (
    <KartuSimulasi
      {...nominal}
      namaMetode={data.method_display_name}
      onDiterima={() => {
        setKartuDiterima(true);
      }}
    />
  ) : null;
  // Kartu: pilihan hasil baru tampil setelah formulir kartu simulasi lolos, seperti halaman kartu sesungguhnya.
  const pilihHasil = menunggu && (jenis !== "kartu" || kartuDiterima);
  return (
    <section aria-labelledby="judul-simulasi" className="kp-halaman">
      <PageHeader
        title="Simulasi pembayaran"
        titleId="judul-simulasi"
        badge={
          <p className="kp-baris-status">
            <Badge tone="warning">SIMULASI</Badge>
          </p>
        }
      />
      {penanda}
      <div className="kp-sim-tata">
        <div className="kp-sim-tata__utama">
          {panelMetode}
          {jenis === "kartu" && kartuDiterima && menunggu ? (
            <Alert variant="success" title="Format kartu simulasi valid">
              Data kartu tidak dikirim ke server dan sudah dihapus dari halaman. Pilih hasil pembayaran di bawah.
            </Alert>
          ) : null}
          {galatAksi === null ? null : (
            <Alert variant="danger" title="Hasil simulasi belum dapat diterapkan">
              {(galatAksi.kode === null ? undefined : PESAN_KODE[galatAksi.kode]) ?? galatAksi.pesan}
            </Alert>
          )}
          {pilihHasil ? (
            <section aria-labelledby="judul-pilih-hasil" className="kp-panel">
              <h2 id="judul-pilih-hasil" ref={judulHasil} tabIndex={-1}>
                Pilih hasil pembayaran (SIMULASI)
              </h2>
              <p>Hasil diproses seperti pemberitahuan dari payment gateway. Invoice menjadi Lunas hanya bila pembayaran berhasil.</p>
              <div className="kp-baris-aksi kp-sim-hasil">
                {PILIHAN.map((x) => (
                  <Button
                    key={x.hasil}
                    variant={x.varian}
                    onClick={() => void jalankan(x.hasil)}
                    disabled={memproses !== null && memproses !== x.hasil}
                    loading={memproses === x.hasil}
                    loadingLabel="Memproses simulasi..."
                  >
                    {x.label}
                  </Button>
                ))}
              </div>
            </section>
          ) : menunggu ? null : (
            <>
              <Alert variant={p.status === "captured" ? "success" : "info"} title={labelStatusBayar(p)}>
                {p.status === "captured"
                  ? "Pembayaran simulasi diterima dan invoice berstatus Lunas."
                  : "Pembayaran ini tidak lagi menunggu. Pilih metode lagi di halaman invoice untuk membuat pembayaran baru."}
              </Alert>
              {/* Langkah berikutnya satu-satunya setelah hasil final (TD-1742): tombol utama, bukan tautan teks. */}
              <div className="kp-baris-aksi kp-sim-hasil">
                <Link className="rs-btn rs-btn--primary" href={ruteInvoice(data.b2b_invoice_id)} prefetch={false}>
                  Kembali ke invoice {data.invoice_number}
                </Link>
              </div>
            </>
          )}
        </div>
        <section aria-labelledby="judul-rincian-simulasi" className="kp-panel kp-sim-tata__rincian">
          <h2 id="judul-rincian-simulasi">Rincian pembayaran</h2>
          <dl className="kp-profil kp-profil--rapat">
            <dt>Invoice</dt>
            <dd>
              <Link href={ruteInvoice(data.b2b_invoice_id)}>{data.invoice_number}</Link>
            </dd>
            <dt>Referensi pembayaran</dt>
            <dd>{data.gateway_order_ref}</dd>
            <dt>Metode</dt>
            <dd>{data.method_display_name}</dd>
            <dt>Total invoice</dt>
            <dd>{formatRupiah(p.invoice_amount_idr)}</dd>
            <dt>Biaya layanan pembayaran</dt>
            <dd>{formatRupiah(p.fee_idr)}</dd>
            <dt>Total dibayar</dt>
            <dd>
              <strong>{formatRupiah(p.amount_idr)}</strong>
            </dd>
            <dt>Bayar sebelum</dt>
            <dd>{formatWib(p.expires_at)}</dd>
            <dt>Status pembayaran</dt>
            <dd>{labelStatusBayar(p)}</dd>
          </dl>
        </section>
      </div>
      {menunggu ? (
        <p className="kp-tautan-kembali">
          <Link href={ruteInvoice(data.b2b_invoice_id)} prefetch={false}>
            Kembali ke invoice {data.invoice_number}
          </Link>
        </p>
      ) : null}
    </section>
  );
}
