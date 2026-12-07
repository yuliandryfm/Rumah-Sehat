"use client";

import { Alert, Button, Checkbox, DataTable, PageHeader, RadioCard, RadioCardGroup, Skeleton, TextField } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienKatalog, type ButirKatalog, type Gagal, type KlienKatalog } from "../../lib/katalog/klien.ts";
import { formatRupiah, teksPeserta } from "../../lib/katalog/model.ts";
import {
  KODE_RINGKASAN_BERUBAH,
  KODE_RINGKASAN_SUDAH_DIPAKAI,
  buatKlienPesanan,
  type GagalPesanan,
  type IsianPesanan,
  type KlienPesanan,
  type LokasiPesanan,
  type RingkasanHarga,
} from "../../lib/pesanan/klien.ts";
import {
  PANJANG_ALAMAT_MAKS,
  TEKS_SYARAT_PEMESANAN,
  labelBarisPajak,
  labelLokasi,
  rutePesanan,
  rutePesananDibuat,
  teksJumlahPeserta,
} from "../../lib/pesanan/model.ts";

export interface FormPesananProps {
  readonly csrfToken: string;
  /** `catalog_item_id` dari URL (tidak dipercaya; paket yang tidak ada di katalog tampil "Data tidak ditemukan"). */
  readonly paketId: string;
  /** Hanya untuk test. */
  readonly klienKatalog?: KlienKatalog;
  readonly klienPesanan?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/** Galat kotak centang syarat bila konfirmasi ditekan tanpa centang (DG §5.3: menyebut cara memperbaiki). */
export const PESAN_WAJIB_SETUJU = "Centang persetujuan syarat pemesanan untuk melanjutkan konfirmasi.";

const arahkanBawaan = (url: string) => {
  window.location.assign(url);
};

/**
 * Formulir pesanan korporat (brief web korporat KR-22 dan KR-23, US-1906 AC1-AC4, CR-047 Paket 3): satu paket + satu
 * lokasi + jumlah peserta, lalu ringkasan harga dari server (harga per peserta, jumlah ditagih, baris "Pajak PPN"
 * terpisah, total) dan konfirmasi. Semua angka dari server; margin bukan baris (AB-13). Tombol konfirmasi terkunci
 * "Memproses..." selama permintaan (KU-05); kiriman ulang memakai ringkasan yang sama sehingga server mengembalikan
 * pesanan yang sama. Harga atau ketersediaan berubah (`3123`): ringkasan terbaru dimuat dan wajib disetujui ulang
 * (US-1906 AC4). Kotak centang syarat pemesanan wajib dicentang sebelum konfirmasi; tombol konfirmasi tetap aktif dan menekannya tanpa
 * centang menampilkan galat di kotak centang tanpa mengirim apa pun (KEPUTUSAN-168, KEPUTUSAN-1440). Teks syarat masih dummy
 * (keputusan user B, KEPUTUSAN-1224) dan wajib diganti teks yang disetujui legal sebelum produksi (TD-381). Tombol
 * mengikuti brief "Konfirmasi pesanan dan terbitkan invoice"; pesanan baru diarahkan ke layar KR-24 (CR-047 Paket 5b,
 * TD-382), kiriman ulang yang mengembalikan pesanan yang sama ke detail pesanan.
 */
export function FormPesanan({ csrfToken, paketId, klienKatalog, klienPesanan, arahkan }: FormPesananProps) {
  const katalog = useMemo(() => klienKatalog ?? buatKlienKatalog(csrfToken), [klienKatalog, csrfToken]);
  const api = useMemo(() => klienPesanan ?? buatKlienPesanan(csrfToken), [klienPesanan, csrfToken]);
  const pindah = arahkan ?? arahkanBawaan;
  const [paket, setPaket] = useState<ButirKatalog | null | undefined>(undefined);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [lokasi, setLokasi] = useState<LokasiPesanan>("partner_site");
  const [alamat, setAlamat] = useState("");
  const [jumlah, setJumlah] = useState("");
  const [isianGalat, setIsianGalat] = useState<Readonly<Record<string, string>>>({});
  const [galat, setGalat] = useState<GagalPesanan | null>(null);
  const [ringkasan, setRingkasan] = useState<RingkasanHarga | null>(null);
  const [isianTerkirim, setIsianTerkirim] = useState<IsianPesanan | null>(null);
  const [berubah, setBerubah] = useState(false);
  const [memuat, setMemuat] = useState(false);
  const [setuju, setSetuju] = useState(false);
  const [galatSetuju, setGalatSetuju] = useState<string | null>(null);
  const judulRingkasan = useRef<HTMLHeadingElement>(null);
  const kotakSetuju = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void (async () => {
      const h = await katalog.daftar();
      if (h.ok) setPaket(h.data.find((b) => b.catalog_item_id === paketId) ?? null);
      else setGalatMuat(h);
    })();
  }, [katalog, paketId]);

  useEffect(() => {
    if (ringkasan !== null) judulRingkasan.current?.focus();
  }, [ringkasan]);

  if (adalahGalatAkses(galatMuat)) {
    return <GalatAkses galat={galatMuat} {...(arahkan === undefined ? {} : { arahkan })} />;
  }

  const keKatalog = (
    <p className="kp-tautan-kembali">
      <Link href="/katalog" prefetch={false}>
        Kembali ke katalog
      </Link>
    </p>
  );

  if (paket === null) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader
          title="Data tidak ditemukan"
          titleId="judul-tidak-ditemukan"
          description="Paket ini tidak tersedia untuk perusahaan Anda. Pilih paket dari katalog."
        />
        {keKatalog}
      </section>
    );
  }

  if (paket === undefined) {
    return (
      <section aria-labelledby="judul-pesan" className="kp-halaman">
        <PageHeader title="Pesan paket" titleId="judul-pesan" />
        {galatMuat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Paket tidak dapat dimuat">{galatMuat.pesan}</Alert>
        )}
        {keKatalog}
      </section>
    );
  }

  const isian = (): IsianPesanan => ({
    catalog_item_id: paket.catalog_item_id,
    location_kind: lokasi,
    onsite_address: lokasi === "onsite" ? alamat : null,
    participant_count: Number(jumlah),
  });

  const terimaGalat = (g: GagalPesanan) => {
    setGalat(g);
    setIsianGalat(g.isian);
  };

  const lihatRingkasan = async (kirim: IsianPesanan): Promise<RingkasanHarga | null> => {
    const h = await api.ringkas(kirim);
    if (!h.ok) {
      terimaGalat(h);
      setRingkasan(null);
      return null;
    }
    setGalat(null);
    setIsianGalat({});
    setIsianTerkirim(kirim);
    setRingkasan(h.data);
    return h.data;
  };

  const kirimIsian = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (memuat) return;
    const lokal: Record<string, string> = {};
    if (!/^\d+$/.test(jumlah.trim()) || Number(jumlah) < 1) {
      lokal["participant_count"] = "Isi jumlah peserta dengan angka bulat minimal 1.";
    }
    if (lokasi === "onsite" && alamat.trim() === "") lokal["onsite_address"] = "Isi alamat pelaksanaan di kantor perusahaan.";
    if (Object.keys(lokal).length > 0) {
      setIsianGalat(lokal);
      setGalat(null);
      return;
    }
    setMemuat(true);
    setBerubah(false);
    await lihatRingkasan(isian());
    setMemuat(false);
  };

  const konfirmasi = async () => {
    if (memuat || ringkasan === null || isianTerkirim === null) return;
    if (!setuju) {
      // Tombol utama tidak dinonaktifkan untuk validasi (KEPUTUSAN-168, DG §4; KEPUTUSAN-1440): galat di kotak centang
      // dan fokus pindah ke sana (DG §5.3). Tidak ada permintaan yang dikirim.
      setGalatSetuju(PESAN_WAJIB_SETUJU);
      kotakSetuju.current?.querySelector("input")?.focus();
      return;
    }
    setMemuat(true);
    const h = await api.konfirmasi(ringkasan, isianTerkirim);
    if (h.ok) {
      // Pesanan baru ke layar KR-24 (TD-382); kiriman ulang yang mengembalikan pesanan yang sama ke detail pesanan.
      const id = h.data.pesanan.corporate_order_id;
      pindah(h.data.baru ? rutePesananDibuat(id) : rutePesanan(id));
      return;
    }
    if (h.kode === KODE_RINGKASAN_BERUBAH || h.kode === KODE_RINGKASAN_SUDAH_DIPAKAI) {
      // Nilai terbaru dari server, lalu wajib disetujui ulang (US-1906 AC4).
      const baru = await lihatRingkasan(isianTerkirim);
      if (baru !== null) setBerubah(true);
    } else {
      terimaGalat(h);
    }
    setMemuat(false);
  };

  const ubah = () => {
    setRingkasan(null);
    setBerubah(false);
    setGalat(null);
  };

  if (ringkasan !== null) {
    const r = ringkasan;
    return (
      <section aria-labelledby="judul-ringkasan" className="kp-halaman">
        <PageHeader title="Ringkasan pesanan" titleId="judul-ringkasan" titleRef={judulRingkasan} titleFocusable />
        {berubah ? (
          <Alert variant="warning" title="Harga atau ketersediaan paket berubah">
            Ringkasan di bawah memakai nilai terbaru. Tinjau lalu konfirmasi ulang bila sudah sesuai.
          </Alert>
        ) : null}
        {galat === null ? null : <Alert variant="danger" title="Pesanan belum dibuat">{galat.pesan}</Alert>}
        <div className="kp-dua-kolom">
          <section aria-labelledby="judul-isi-pesanan" className="kp-panel">
            <h2 id="judul-isi-pesanan">Pesanan</h2>
            <dl className="kp-profil">
              <dt>Paket</dt>
              <dd>{r.service_name}</dd>
              <dt>Rekanan</dt>
              <dd>{r.partner_name}</dd>
              <dt>Lokasi</dt>
              <dd>{labelLokasi(r.location_kind)}</dd>
              {r.location_kind === "onsite" && r.onsite_address !== null && r.onsite_address !== undefined ? (
                <>
                  <dt>Alamat pelaksanaan</dt>
                  <dd>{r.onsite_address}</dd>
                </>
              ) : null}
              <dt>Jumlah peserta</dt>
              <dd>{teksJumlahPeserta(r.participant_count)}</dd>
            </dl>
            <p>
              <Button variant="text" onClick={ubah} disabled={memuat}>
                Ubah pesanan
              </Button>
            </p>
          </section>
          <section aria-labelledby="judul-rincian-harga" className="kp-panel">
            <h2 id="judul-rincian-harga">Rincian harga</h2>
            {r.billed_at_minimum ? (
              <Alert variant="info" title="Ditagih sebanyak peserta minimum">
                Jumlah peserta kurang dari minimum paket ({teksJumlahPeserta(r.min_participants)}), sehingga tagihan dihitung
                untuk {teksJumlahPeserta(r.billed_participants)}.
              </Alert>
            ) : null}
            <DataTable framed={false} className="kp-rincian" caption="Rincian harga pesanan">
              <tbody>
                <tr>
                  <th scope="row">Harga per peserta</th>
                  <td className="rs-dt__num">{formatRupiah(r.unit_price_idr)}</td>
                </tr>
                <tr>
                  <th scope="row">Jumlah ditagih</th>
                  <td className="rs-dt__num">{teksJumlahPeserta(r.billed_participants)}</td>
                </tr>
                <tr>
                  <th scope="row">Subtotal</th>
                  <td className="rs-dt__num">{formatRupiah(r.subtotal_idr)}</td>
                </tr>
                <tr>
                  <th scope="row">{labelBarisPajak(r.tax_treatment, r.tax_rate_bp)}</th>
                  <td className="rs-dt__num">{formatRupiah(r.tax_idr)}</td>
                </tr>
                <tr className="rs-dt__total">
                  <th scope="row">Total</th>
                  <td className="rs-dt__num">
                    {formatRupiah(r.total_idr)}
                  </td>
                </tr>
              </tbody>
            </DataTable>
            <p className="kp-catatan">Harga dikunci saat Anda mengonfirmasi.</p>
            <div ref={kotakSetuju}>
              <Checkbox
                label={TEKS_SYARAT_PEMESANAN}
                checked={setuju}
                onChange={(e) => {
                  setSetuju(e.target.checked);
                  if (e.target.checked) setGalatSetuju(null);
                }}
                {...(galatSetuju === null ? {} : { error: galatSetuju })}
              />
            </div>
            <p className="kp-baris-aksi kp-kiri">
              <Button onClick={() => void konfirmasi()} loading={memuat}>
                Konfirmasi pesanan dan terbitkan invoice
              </Button>
            </p>
          </section>
        </div>
      </section>
    );
  }

  return (
    <section aria-labelledby="judul-pesan" className="kp-halaman">
      <PageHeader title={`Pesan ${paket.service_name}`} titleId="judul-pesan" />
      {galat === null ? null : <Alert variant="danger" title="Ringkasan tidak dapat dibuat">{galat.pesan}</Alert>}
      <div className="kp-panel kp-form-kolom">
        <form className="kp-form" noValidate onSubmit={(e) => void kirimIsian(e)}>
          <RadioCardGroup legend="Lokasi pelaksanaan" {...(isianGalat["location_kind"] === undefined ? {} : { error: isianGalat["location_kind"] })}>
            <RadioCard
              name="lokasi"
              value="partner_site"
              title={`Di klinik/lab rekanan: ${paket.partner_name}, ${paket.partner_city}, ${paket.partner_province}`}
              checked={lokasi === "partner_site"}
              onChange={() => {
                setLokasi("partner_site");
              }}
            />
            {paket.onsite_available ? (
              <RadioCard
                name="lokasi"
                value="onsite"
                title="Di kantor perusahaan (on-site)"
                checked={lokasi === "onsite"}
                onChange={() => {
                  setLokasi("onsite");
                }}
              />
            ) : null}
          </RadioCardGroup>
          {lokasi === "onsite" ? (
            <TextField
              label="Alamat pelaksanaan"
              hint="Alamat kantor tempat pemeriksaan dilaksanakan."
              value={alamat}
              maxLength={PANJANG_ALAMAT_MAKS}
              autoComplete="street-address"
              onChange={(e) => {
                setAlamat(e.target.value);
              }}
              {...(isianGalat["onsite_address"] === undefined ? {} : { error: isianGalat["onsite_address"] })}
            />
          ) : null}
          <TextField
            label="Jumlah peserta"
            hint={`Kapasitas paket: ${teksPeserta(paket)}. Kurang dari minimum tetap ditagih sebanyak peserta minimum.`}
            inputMode="numeric"
            value={jumlah}
            onChange={(e) => {
              setJumlah(e.target.value);
            }}
            {...(isianGalat["participant_count"] === undefined ? {} : { error: isianGalat["participant_count"] })}
          />
          <Button type="submit" loading={memuat}>
            Lihat ringkasan
          </Button>
        </form>
      </div>
      {keKatalog}
    </section>
  );
}
