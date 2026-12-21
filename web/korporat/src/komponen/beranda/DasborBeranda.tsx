"use client";

import { Alert, Badge, Button, ChevronCell, ChevronHeader, ClickableRow, DataTable, EmptyState, Icon, Skeleton, StatusBadge, TwoLineCell, type IconName } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import {
  buatKlienBeranda,
  type Gagal,
  type InvoiceBelumLunas,
  type JadwalTerdekat,
  type KlienBeranda,
  type RingkasanBeranda,
  type RingkasanPesanan,
} from "../../lib/beranda/klien.ts";
import { formatAngka, formatTanggalHari, formatTanggalPendek, jamWib, jumlahPesanan, rincianPesanan, sapaan } from "../../lib/beranda/dasbor.ts";
import { KODE_CSRF_DITOLAK } from "../../lib/hr/klien.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import {
  RUTE_BUAT_PESANAN,
  bagianWaktuDi,
  formatJadwalPendek,
  labelLokasi,
  labelStatusInvoice,
  labelStatusPesanan,
  nomorPesanan,
  rutePesanan,
} from "../../lib/pesanan/model.ts";
import { ruteInvoice } from "../../lib/tagihan/model.ts";
import { GalatAkses } from "../hr/GalatAkses.tsx";
import { Ilustrasi, SeniLayanan, type JenisSeniLayanan } from "../Ilustrasi.tsx";
import { useSaya } from "../KonteksSaya.tsx";
import { SelPelaksanaan } from "../pesanan/SelPelaksanaan.tsx";

const PESAN_RINGKASAN_UMUM = "Ringkasan belum bisa ditampilkan. Coba lagi beberapa saat lagi.";

/** Pesan galat bahasa biasa: 403 selain penolakan CSRF bukan "menu belum dapat dipakai" di Beranda perusahaan Aktif. */
function pesanGalat(g: Gagal): string {
  return g.status === 403 && g.kode !== KODE_CSRF_DITOLAK ? PESAN_RINGKASAN_UMUM : g.pesan;
}

/** Layanan korporat per jenis paket (US-1905; jenis yang ada di katalog), menaut ke kelompoknya di katalog. */
const LAYANAN: readonly { readonly jenis: JenisSeniLayanan; readonly judul: string; readonly kalimat: string }[] = [
  { jenis: "mass_mcu", judul: "Medical check-up", kalimat: "Paket MCU untuk karyawan dari klinik dan lab rekanan." },
  { jenis: "mass_vaccination", judul: "Vaksinasi karyawan", kalimat: "Paket vaksinasi untuk karyawan bersama rekanan." },
  { jenis: "mass_lab", judul: "Pemeriksaan lab", kalimat: "Paket pemeriksaan laboratorium dari lab rekanan." },
];

const IKON_PAKET: Record<string, IconName> = { mass_mcu: "stethoscope", mass_vaccination: "vaccines", mass_lab: "science" };

type Nada = "amber" | "jingga" | "teal" | "biru" | "ungu" | "hijau";

interface UbinProps {
  readonly ikon: IconName;
  readonly nada: Nada;
  readonly label: string;
  readonly nilai: ReactNode;
  readonly satuan?: string;
  readonly detail?: ReactNode;
  readonly tautan?: { readonly href: string; readonly teks: string };
}

/** Ubin angka arah B: kotak ikon bernada kategori di kiri, label, nilai besar, keterangan, tautan. */
function Ubin({ ikon, nada, label, nilai, satuan, detail, tautan }: UbinProps) {
  return (
    <li className={`kp-ubin kp-ubin--${nada}`}>
      <span className="kp-ubin__ikon">
        <Icon name={ikon} />
      </span>
      <div className="kp-ubin__isi">
        <p className="kp-ubin__label">{label}</p>
        <p className="kp-ubin__nilai">
          {nilai}
          {satuan === undefined ? null : <span className="kp-ubin__satuan">{satuan}</span>}
        </p>
        {detail === undefined ? null : <p className="kp-ubin__detail">{detail}</p>}
        {tautan === undefined ? null : (
          <Link className="kp-ubin__tautan" href={tautan.href} prefetch={false}>
            {tautan.teks}
            <Icon name="chevron_right" size={16} />
          </Link>
        )}
      </div>
    </li>
  );
}

function PerluTindakan({ r }: { readonly r: RingkasanBeranda }) {
  const u = r.unpaid_invoices;
  const menunggu = r.orders.awaiting_payment;
  if (u.count === 0 && menunggu === 0) {
    return (
      <p className="kp-dasbor__beres">
        <span className="kp-dasbor__beres-ikon">
          <Icon name="check" />
        </span>
        <span>Tidak ada invoice atau pesanan yang menunggu pembayaran.</span>
      </p>
    );
  }
  return (
    <ul className="kp-ubin-grid kp-ubin-grid--2">
      <Ubin
        ikon="request_quote"
        nada="amber"
        label="Invoice belum dibayar"
        nilai={formatRupiah(u.total_idr)}
        detail={
          u.nearest_due_date === null || u.nearest_due_date === undefined
            ? `${String(u.count)} invoice`
            : `${String(u.count)} invoice · jatuh tempo terdekat ${formatTanggalPendek(u.nearest_due_date)}`
        }
        tautan={{ href: "/tagihan", teks: "Lihat tagihan" }}
      />
      <Ubin
        ikon="receipt_long"
        nada="jingga"
        label="Menunggu pembayaran"
        nilai={formatAngka(menunggu)}
        satuan="pesanan"
        detail="Pesanan berlanjut ke penjadwalan setelah invoice lunas."
        tautan={{ href: "/pesanan", teks: "Lihat pesanan" }}
      />
    </ul>
  );
}

function Ringkasan({ r }: { readonly r: RingkasanBeranda }) {
  return (
    <ul className="kp-ubin-grid">
      <Ubin
        ikon="group"
        nada="ungu"
        label="Peserta"
        nilai={formatAngka(r.participants.active_count)}
        satuan="karyawan"
        detail={`dalam ${formatAngka(r.participants.group_count)} grup`}
        tautan={{ href: "/peserta", teks: "Lihat peserta" }}
      />
      <Ubin
        ikon="receipt_long"
        nada="teal"
        label="Pesanan"
        nilai={formatAngka(jumlahPesanan(r.orders))}
        satuan="pesanan"
        detail={rincianPesanan(r.orders)}
        tautan={{ href: "/pesanan", teks: "Semua pesanan" }}
      />
      <Ubin
        ikon="description"
        nada="biru"
        label={`Nilai pesanan ${String(r.order_value_this_year.year)}`}
        nilai={formatRupiah(r.order_value_this_year.total_idr)}
        detail="Termasuk PPN, tanpa pesanan yang dibatalkan."
      />
      <Ubin
        ikon="supervisor_account"
        nada="hijau"
        label="Tim HR"
        nilai={formatAngka(r.hr_team.active_count)}
        satuan="HR aktif"
        tautan={{ href: "/kelola-hr", teks: "Undang rekan HR" }}
      />
    </ul>
  );
}

function AlertJatuhTempo({ r }: { readonly r: RingkasanBeranda }) {
  const u = r.unpaid_invoices;
  if (u.overdue_count === 0) return null;
  const pertama = u.items.find((i) => i.status === "overdue");
  const satu = u.overdue_count === 1 && pertama !== undefined;
  return (
    <Alert variant="warning" title={`${formatAngka(u.overdue_count)} invoice lewat jatuh tempo`}>
      <p>
        {satu
          ? `${pertama.invoice_number} untuk ${pertama.service_name} jatuh tempo ${formatTanggalHari(pertama.due_date)}. `
          : "Segera selesaikan pembayaran invoice yang lewat jatuh tempo. "}
        Pilih metode pembayaran di halaman invoice; status menjadi Lunas setelah pembayaran dikonfirmasi.
      </p>
      <Link className="rs-btn rs-btn--secondary kp-alert-aksi" href={satu ? ruteInvoice(pertama.invoice_number) : "/tagihan"} prefetch={false}>
        {satu ? "Lihat invoice" : "Lihat tagihan"}
      </Link>
    </Alert>
  );
}

function PesananTerbaru({ pesanan, galat }: { readonly pesanan: readonly RingkasanPesanan[] | null; readonly galat: Gagal | null }) {
  return (
    <section aria-labelledby="judul-pesanan-terbaru" className="kp-panel kp-panel--tabel kp-dasbor__kartu">
      <div className="kp-dasbor__kepala-kartu">
        <h2 id="judul-pesanan-terbaru">Pesanan terbaru</h2>
        <Link href="/pesanan" prefetch={false}>
          Lihat semua pesanan
        </Link>
      </div>
      {galat === null ? null : (
        <div className="kp-panel__isi">
          <Alert variant="danger" title="Pesanan terbaru tidak dapat dimuat">
            {pesanGalat(galat)}
          </Alert>
        </div>
      )}
      {pesanan === null && galat === null ? (
        <div className="kp-panel__isi">
          <Skeleton lines={4} />
        </div>
      ) : null}
      {pesanan !== null && pesanan.length === 0 ? (
        <EmptyState
          title="Belum ada pesanan"
          headingLevel={3}
          icon="receipt_long"
          description="Pesanan layanan untuk karyawan akan tampil di sini beserta statusnya."
          action={
            <Link className="rs-btn rs-btn--secondary" href="/katalog" prefetch={false}>
              Lihat katalog
            </Link>
          }
        />
      ) : null}
      {pesanan !== null && pesanan.length > 0 ? (
        <DataTable caption="Pesanan terbaru perusahaan Anda" framed={false}>
          <thead>
            <tr>
              <th scope="col" className="kp-dasbor-kol-lebar">
                Nomor
              </th>
              <th scope="col">Layanan dan rekanan</th>
              <th scope="col" className="kp-dasbor-kol-lebar">
                Pelaksanaan
              </th>
              <th scope="col" className="kp-kol-status kp-dasbor-kol-lebar">
                Status
              </th>
              <ChevronHeader />
            </tr>
          </thead>
          <tbody>
            {pesanan.map((p) => {
              const s = labelStatusPesanan(p.status);
              const nomor = nomorPesanan(p);
              return (
                <ClickableRow key={p.corporate_order_id}>
                  {/* Nomor pesanan (TD-573) sebagai teks; tautan baris tetap di nama layanan karena kolom ini disembunyikan
                      di ponsel (tautan tersembunyi tidak dapat difokus). */}
                  <td className="kp-dasbor-kol-lebar kp-nomor">{nomor ?? "-"}</td>
                  <td>
                    <span className="kp-paket-sel">
                      <span className="kp-paket-sel__ikon" aria-hidden="true">
                        <Icon name={IKON_PAKET[p.package_kind ?? ""] ?? "receipt_long"} size={18} />
                      </span>
                      <span>
                        <TwoLineCell
                          primary={
                            <Link className="kp-tautan-tabel" href={rutePesanan(p.corporate_order_id)} prefetch={false} data-row-link="">
                              {p.service_name}
                            </Link>
                          }
                          secondary={p.partner_name}
                        />
                        {/* Ponsel (<600 px): nomor, pelaksanaan, dan status di bawah nama layanan, bukan kolom yang terpotong. */}
                        <span className="kp-dasbor-ponsel">
                          {nomor === null ? null : <span className="kp-nomor kp-dasbor-ponsel__nomor">{nomor}</span>}
                          <SelPelaksanaan status={p.status} mulai={p.schedule_starts_at} zona={p.schedule_time_zone} />
                          <StatusBadge tone={s.tone} label={s.label} />
                        </span>
                      </span>
                    </span>
                  </td>
                  <td className="kp-dasbor-kol-lebar">
                    <SelPelaksanaan status={p.status} mulai={p.schedule_starts_at} zona={p.schedule_time_zone} />
                  </td>
                  <td className="kp-dasbor-kol-lebar">
                    <StatusBadge tone={s.tone} label={s.label} />
                  </td>
                  <ChevronCell />
                </ClickableRow>
              );
            })}
          </tbody>
        </DataTable>
      ) : null}
    </section>
  );
}

/** Satu jadwal terdekat: blok tanggal bergaya kalender, paket dan klinik, jam berzona lokasi, lokasi, dan peserta. */
function ButirJadwal({ j, sekarang }: { readonly j: JadwalTerdekat; readonly sekarang: Date }) {
  const jadwal = formatJadwalPendek(j.starts_at, j.time_zone);
  const hariIni = jadwal !== null && bagianWaktuDi(sekarang, j.time_zone)?.tanggal === jadwal.tanggalKalender;
  return (
    <li className="kp-agenda__butir">
      <span className="kp-agenda__tanggal" aria-hidden="true">
        <span className="kp-agenda__hari">{jadwal?.hari ?? "-"}</span>
        <span className="kp-agenda__angka">{jadwal?.tanggalAngka ?? "-"}</span>
        <span className="kp-agenda__bulan">{jadwal?.bulan ?? ""}</span>
      </span>
      <span className="kp-agenda__isi">
        <span className="kp-agenda__judul">
          <Link className="kp-tautan-tabel" href={rutePesanan(j.corporate_order_id)} prefetch={false}>
            {j.service_name}
          </Link>
          {hariIni ? <Badge tone="info">Hari ini</Badge> : null}
        </span>
        <span className="kp-agenda__meta">
          <span className="kp-sel-ikon">
            <Icon name="schedule" size={16} />
            <span>{jadwal === null ? "Jadwal tidak dapat ditampilkan" : `${jadwal.tanggalPenuh}, ${jadwal.jam}`}</span>
          </span>
          <span className="kp-sel-ikon">
            <Icon name={j.location_kind === "onsite" ? "domain" : "location_on"} size={16} />
            <span>{j.location_kind === "onsite" ? `${labelLokasi(j.location_kind)} · ${j.partner_name}` : j.partner_name}</span>
          </span>
          <span className="kp-sel-ikon">
            <Icon name="group" size={16} />
            <span>{`${formatAngka(j.participant_count)} peserta`}</span>
          </span>
        </span>
      </span>
    </li>
  );
}

/**
 * Jadwal terdekat (KEPUTUSAN-1439 "jadwal terdekat", TD-572): paling banyak 3 pesanan Terjadwal yang hari pelaksanaannya
 * hari ini atau sesudahnya, terdekat dulu, supaya HR dapat mengatur karyawan. Tanpa jadwal tetapi ada pesanan lunas yang
 * menunggu jadwal: kalimat keadaan. Tanpa keduanya: bagian tidak tampil (tidak ada yang perlu diperhatikan).
 */
function JadwalTerdekatBagian({ r, sekarang }: { readonly r: RingkasanBeranda; readonly sekarang: Date }) {
  const u = r.upcoming_schedules;
  const menunggu = r.orders.paid_awaiting_schedule;
  if (u.count === 0 && menunggu === 0) return null;
  return (
    <section aria-labelledby="judul-jadwal-terdekat" className="kp-panel kp-dasbor__kartu kp-agenda">
      <div className="kp-dasbor__kepala-kartu">
        <h2 id="judul-jadwal-terdekat">Jadwal terdekat</h2>
        <Link href="/pesanan" prefetch={false}>
          Lihat semua pesanan
        </Link>
      </div>
      {u.items.length > 0 ? (
        <ul className="kp-agenda__daftar">
          {u.items.map((j) => (
            <ButirJadwal key={j.corporate_order_id} j={j} sekarang={sekarang} />
          ))}
        </ul>
      ) : null}
      {u.count > u.items.length ? (
        <p className="kp-catatan">{`${formatAngka(u.items.length)} dari ${formatAngka(u.count)} jadwal ditampilkan, terdekat dulu.`}</p>
      ) : null}
      {menunggu > 0 ? (
        <p className="kp-catatan kp-agenda__menunggu">
          <Icon name="schedule" size={16} />
          <span>{`${formatAngka(menunggu)} pesanan lunas menunggu jadwal. Jadwal tampil di sini setelah ditetapkan Ruang Sehat bersama klinik pelaksana.`}</span>
        </p>
      ) : null}
    </section>
  );
}

function ButirInvoice({ i }: { readonly i: InvoiceBelumLunas }) {
  const s = labelStatusInvoice(i.status);
  return (
    <li className="kp-invoice-butir">
      <span className="kp-invoice-butir__nomor">
        <Link className="kp-tautan-tabel" href={ruteInvoice(i.invoice_number)} prefetch={false}>
          {i.invoice_number}
        </Link>
        <Badge tone={s.tone}>{s.label}</Badge>
      </span>
      <span className="kp-invoice-butir__jumlah kp-angka">{formatRupiah(i.total_idr)}</span>
      <span className="kp-invoice-butir__meta">
        <span>{i.service_name}</span>
        <span>Jatuh tempo {formatTanggalPendek(i.due_date)}</span>
      </span>
    </li>
  );
}

function InvoicePerluDibayar({ r }: { readonly r: RingkasanBeranda | null }) {
  const u = r?.unpaid_invoices;
  return (
    <section aria-labelledby="judul-invoice-dibayar" className="kp-panel kp-dasbor__kartu">
      <div className="kp-dasbor__kepala-kartu">
        <h2 id="judul-invoice-dibayar">Invoice perlu dibayar</h2>
        <Link href="/tagihan" prefetch={false}>
          Semua tagihan
        </Link>
      </div>
      {u === undefined ? <Skeleton lines={3} /> : null}
      {u?.count === 0 ? (
        <EmptyState title="Tidak ada invoice yang perlu dibayar" headingLevel={3} icon="check" description="Invoice baru terbit saat pesanan dikonfirmasi." />
      ) : null}
      {u !== undefined && u.count > 0 ? (
        <>
          <ul className="kp-invoice-daftar">
            {u.items.map((i) => (
              <ButirInvoice key={i.b2b_invoice_id} i={i} />
            ))}
          </ul>
          {u.count > u.items.length ? (
            <p className="kp-catatan">
              {`${formatAngka(u.items.length)} dari ${formatAngka(u.count)} invoice ditampilkan, jatuh tempo terdekat dulu.`}
            </p>
          ) : null}
          <p className="kp-invoice-total">
            <span>Total belum dibayar</span>
            <span className="kp-angka">{formatRupiah(u.total_idr)}</span>
          </p>
        </>
      ) : null}
    </section>
  );
}

export interface DasborBerandaProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienBeranda;
  readonly sekarang?: () => Date;
  readonly arahkan?: (url: string) => void;
}

/**
 * Dasbor Beranda perusahaan Aktif (KEPUTUSAN-1439; isi ringkasan "A" disetujui user 2026-12-07 15:34 UTC; tampilan
 * arah B `docs/design/korporat-2026-12/arah-B/arah-B.html`): salam dengan nama HR, tanggal, dan perusahaan; "Buat
 * pesanan" dan "Kelola peserta"; peringatan invoice lewat jatuh tempo; "Perlu tindakan" (invoice belum dibayar, pesanan
 * menunggu pembayaran); ringkasan (peserta dan grup, pesanan per status, nilai pesanan tahun ini, Tim HR dengan tautan
 * "Undang rekan HR"); kartu layanan; pesanan terbaru; invoice perlu dibayar. Angka seluruhnya dari server; tanpa hasil
 * pemeriksaan atau data kesehatan apa pun (BR-143). Tanpa butir "peserta dengan data belum lengkap" (KEPUTUSAN-1884,
 * owner B: data wajib peserta sudah dipaksa saat input).
 */
export function DasborBeranda({ csrfToken, klien, sekarang, arahkan }: DasborBerandaProps) {
  const api = useMemo(() => klien ?? buatKlienBeranda(csrfToken), [klien, csrfToken]);
  const saya = useSaya();
  const [ringkasan, setRingkasan] = useState<RingkasanBeranda | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pesanan, setPesanan] = useState<readonly RingkasanPesanan[] | null>(null);
  const [galatPesanan, setGalatPesanan] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);

  const muat = useCallback(async () => {
    setMemuat(true);
    const [r, p] = await Promise.all([api.ringkasan(), api.pesananTerbaru()]);
    setMemuat(false);
    if (r.ok) {
      setRingkasan(r.data);
      setGalat(null);
    } else setGalat(r);
    if (p.ok) {
      setPesanan(p.data);
      setGalatPesanan(null);
    } else setGalatPesanan(p);
  }, [api]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const galatSesi = galat?.status === 401 ? galat : galatPesanan?.status === 401 ? galatPesanan : null;
  if (galatSesi !== null) return <GalatAkses galat={galatSesi} {...(arahkan === undefined ? {} : { arahkan })} />;

  const data = saya.jenis === "ada" ? saya.saya : null;
  const saatIni = (sekarang ?? (() => new Date()))();
  const jam = jamWib(saatIni);
  const kicker = [ringkasan === null ? null : formatTanggalHari(ringkasan.as_of_date), data?.company.legal_name ?? null].filter(
    (x): x is string => x !== null,
  );

  return (
    <section aria-labelledby="judul-beranda" className="kp-halaman kp-dasbor">
      <div className="kp-hero kp-hero--beranda kp-hero--dasbor" data-ilustrasi="beranda" data-status="aktif">
        <div className="kp-dasbor__sapa">
          {kicker.length === 0 ? null : <p className="kp-dasbor__kicker">{kicker.join(" · ")}</p>}
          <h1 id="judul-beranda">{sapaan(jam, data?.hr.full_name)}</h1>
          <p className="kp-dasbor__kalimat">Pesan layanan kesehatan untuk karyawan, pantau invoice, dan kelola data peserta di satu tempat.</p>
          <div className="kp-dasbor__aksi">
            <Link className="rs-btn rs-btn--primary kp-aksi-utama" href={RUTE_BUAT_PESANAN} prefetch={false}>
              <Icon name="add" />
              Buat pesanan
            </Link>
            <Link className="rs-btn rs-btn--secondary kp-aksi-utama" href="/peserta" prefetch={false}>
              <Icon name="group" />
              Kelola peserta
            </Link>
          </div>
        </div>
        <Ilustrasi jenis="beranda" />
      </div>

      {galat === null ? null : (
        <Alert variant="danger" title="Ringkasan belum bisa dimuat">
          <p>{pesanGalat(galat)}</p>
          <Button variant="secondary" loading={memuat} loadingLabel="Memuat..." onClick={() => void muat()} className="kp-alert-aksi">
            Coba lagi
          </Button>
        </Alert>
      )}

      {ringkasan === null ? null : <AlertJatuhTempo r={ringkasan} />}

      {galat === null ? (
        <>
          <section aria-labelledby="judul-perlu-tindakan" className="kp-dasbor__bagian">
            <h2 id="judul-perlu-tindakan">Perlu tindakan</h2>
            {ringkasan === null ? <Skeleton lines={2} /> : <PerluTindakan r={ringkasan} />}
          </section>
          {ringkasan === null ? null : <JadwalTerdekatBagian r={ringkasan} sekarang={saatIni} />}
          <section aria-labelledby="judul-ringkasan" className="kp-dasbor__bagian">
            <h2 id="judul-ringkasan">Ringkasan</h2>
            {ringkasan === null ? <Skeleton lines={3} /> : <Ringkasan r={ringkasan} />}
          </section>
        </>
      ) : null}

      <section aria-labelledby="judul-layanan" className="kp-dasbor__bagian">
        <div className="kp-dasbor__kepala-bagian">
          <h2 id="judul-layanan">Pesan layanan untuk karyawan</h2>
          <Link href="/katalog" prefetch={false}>
            Lihat semua layanan
          </Link>
        </div>
        <ul className="kp-layanan-grid">
          {LAYANAN.map((l) => (
            <li key={l.jenis} className="kp-layanan" data-jenis={l.jenis}>
              <div className="kp-layanan__seni">
                <SeniLayanan jenis={l.jenis} />
              </div>
              <div className="kp-layanan__teks">
                <h3>{l.judul}</h3>
                <p>{l.kalimat}</p>
                <Link className="kp-ubin__tautan" href={`/katalog#jenis-${l.jenis}`} prefetch={false} aria-label={`Pilih layanan ${l.judul}`}>
                  Pilih layanan
                  <Icon name="chevron_right" size={16} />
                </Link>
              </div>
            </li>
          ))}
        </ul>
      </section>

      <div className="kp-dasbor__dua">
        <PesananTerbaru pesanan={pesanan} galat={galatPesanan} />
        {galat === null ? <InvoicePerluDibayar r={ringkasan} /> : null}
      </div>

      <aside className="kp-dasbor__privasi" aria-labelledby="judul-privasi">
        <span className="kp-dasbor__privasi-ikon">
          <Icon name="shield" />
        </span>
        <p>
          <strong id="judul-privasi">Privasi karyawan terjaga</strong>
          <span>Ruang Sehat tidak menampilkan hasil pemeriksaan, diagnosis, atau data kesehatan karyawan kepada HR. Anda hanya melihat data pesanan, tagihan, dan peserta.</span>
        </p>
      </aside>
    </section>
  );
}
