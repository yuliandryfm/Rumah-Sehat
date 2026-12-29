"use client";

import { Alert, Badge, Button, Card, StatTile, TextField, RingkasPonsel, type ButirRingkas } from "@rs/ui";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode, type SyntheticEvent } from "react";
import {
  buatKlienLaporan,
  type Gagal,
  type KlienLaporan,
  type PilihanRekanan,
  type RingkasanTransaksi,
  type Transaksi,
} from "../../lib/laporan-transaksi/klien.ts";
import {
  BATAS_BARIS_EKSPOR,
  JENIS,
  STATUS,
  formatRupiah,
  labelJenisPesanan,
  labelMetode,
  labelStatusPesanan,
  periksaSaringan,
  samaSaringan,
  saringanAwal,
  simulasi,
  waktuBayar,
  type Saringan,
} from "../../lib/laporan-transaksi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface LaporanTransaksiProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienLaporan;
  /** Hanya untuk test: pengganti jam untuk saringan awal (bulan berjalan WIB). */
  readonly sekarang?: Date;
  /** Hanya untuk test: pengganti unduhan peramban. */
  readonly unduh?: (namaBerkas: string, isi: string) => void;
}

/** Unduhan CSV dari teks di peramban (isi sudah memuat BOM UTF-8 dari server). */
function unduhDiPeramban(namaBerkas: string, isi: string): void {
  const url = URL.createObjectURL(new Blob([isi], { type: "text/csv;charset=utf-8" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = namaBerkas;
  document.body.append(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

function Pilihan({
  label,
  nilai,
  semua,
  opsi,
  onUbah,
}: {
  label: string;
  nilai: string;
  semua: string;
  opsi: readonly { readonly v: string; readonly l: string }[];
  onUbah: (v: string) => void;
}) {
  const id = useId();
  return (
    <div className="rs-field bo-filter">
      <label className="rs-field__label" htmlFor={id}>
        {label}
      </label>
      <select
        id={id}
        className="rs-field__input"
        value={nilai}
        onChange={(e) => {
          onUbah(e.target.value);
        }}
      >
        <option value="">{semua}</option>
        {opsi.map((o) => (
          <option key={o.v} value={o.v}>
            {o.l}
          </option>
        ))}
      </select>
    </div>
  );
}

/** Rincian metode: biaya transaksi pasien, atau MDR QRIS yang dipotong dari bagian rekanan (nilai terkunci). */
function BiayaMetode({ t }: { t: Transaksi }) {
  if (t.mdr_idr !== null) {
    return (
      <>
        <span className="bo-angka">{formatRupiah(t.mdr_idr)}</span>
        <span className="bo-sub">MDR QRIS, dari bagian rekanan</span>
      </>
    );
  }
  return (
    <>
      <span className="bo-angka">{formatRupiah(t.transaction_fee_idr)}</span>
      <span className="bo-sub">Biaya transaksi, dari pasien</span>
    </>
  );
}

/**
 * Isi kolom sekunder di ponsel (pola tabel ringkas, TD-1626): waktu bayar dan metode lebih dulu, lalu komponen harga
 * berurutan seperti kolom desktop. Biaya metode diberi label menurut jenisnya (MDR QRIS dipotong dari bagian rekanan,
 * biaya transaksi dibayar pasien) supaya tidak perlu keterangan tambahan di baris sempit.
 */
function ringkasPonsel(t: Transaksi, w: { readonly tanggal: string; readonly jam: string }, lencanaSimulasi: ReactNode): ButirRingkas[] {
  return [
    { label: "Dibayar", nilai: `${w.tanggal}, ${w.jam}`, penuh: true },
    {
      label: "Metode",
      penuh: true,
      nilai: (
        <>
          {labelMetode(t.payment_method_code)}
          {lencanaSimulasi === null ? null : <> {lencanaSimulasi}</>}
        </>
      ),
    },
    { label: "Harga rekanan", nilai: <span className="bo-angka">{formatRupiah(t.partner_price_idr)}</span> },
    { label: "Margin", nilai: <span className="bo-angka">{formatRupiah(t.margin_idr)}</span> },
    t.mdr_idr === null
      ? { label: "Biaya transaksi pasien", nilai: <span className="bo-angka">{formatRupiah(t.transaction_fee_idr)}</span> }
      : { label: "MDR QRIS", nilai: <span className="bo-angka">{formatRupiah(t.mdr_idr)}</span> },
    { label: "Bagian rekanan", nilai: <span className="bo-angka">{formatRupiah(t.partner_share_idr)}</span> },
  ];
}

/**
 * Laporan transaksi pasien untuk Keuangan dan Super Admin (US-811 AC1, AC3 bagian pasien): pesanan yang sudah dibayar,
 * terbaru dulu, dengan komponen harga dari harga yang dikunci saat pembayaran (bukan laporan payment gateway). Saringan
 * periode (WIB), rekanan, jenis layanan, dan status. Ringkasan dihitung server atas seluruh hasil saringan, bukan satu
 * halaman. Ekspor CSV hanya Keuangan dan tercatat (E-12). Pajak, refund, dan status pembagian dana belum tersedia dan
 * dinyatakan jelas, tidak ditampilkan sebagai nol. Tanpa data pasien. Otorisasi di API Rust.
 */
export function LaporanTransaksi({ csrfToken, klien, sekarang, unduh }: LaporanTransaksiProps) {
  const api = useMemo(() => klien ?? buatKlienLaporan(csrfToken), [klien, csrfToken]);
  const awal = useMemo(() => saringanAwal(sekarang ?? new Date()), [sekarang]);
  const [isian, setIsian] = useState<Saringan>(awal);
  const [terapan, setTerapan] = useState<Saringan>(awal);
  const [galatIsian, setGalatIsian] = useState<{ dari?: string; sampai?: string }>({});
  const [item, setItem] = useState<readonly Transaksi[] | null>(null);
  const [berikutnya, setBerikutnya] = useState<string | null>(null);
  const [ringkasan, setRingkasan] = useState<RingkasanTransaksi | null>(null);
  const [galatRingkasan, setGalatRingkasan] = useState<Gagal | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatEkspor, setGalatEkspor] = useState<Gagal | null>(null);
  const [infoEkspor, setInfoEkspor] = useState<string | null>(null);
  const [rekanan, setRekanan] = useState<readonly PilihanRekanan[]>([]);
  const [memuatLagi, setMemuatLagi] = useState(false);
  const [mengekspor, setMengekspor] = useState(false);
  const urutan = useRef(0);

  useEffect(() => {
    let batal = false;
    void api.rekanan().then((h) => {
      if (!batal && h.ok) setRekanan(h.data);
    });
    return () => {
      batal = true;
    };
  }, [api]);

  const muat = useCallback(
    async (s: Saringan) => {
      const ini = ++urutan.current;
      setItem(null);
      setRingkasan(null);
      setGalat(null);
      setGalatRingkasan(null);
      setGalatEkspor(null);
      setInfoEkspor(null);
      const [daftar, jumlah] = await Promise.all([api.daftar(s, null), api.ringkasan(s)]);
      if (ini !== urutan.current) return;
      if (daftar.ok) {
        setItem(daftar.data.item);
        setBerikutnya(daftar.data.berikutnya);
      } else setGalat(daftar);
      if (jumlah.ok) setRingkasan(jumlah.data);
      else setGalatRingkasan(jumlah);
    },
    [api],
  );

  useEffect(() => {
    void muat(terapan);
  }, [muat, terapan]);

  const terapkan = (e: SyntheticEvent): void => {
    e.preventDefault();
    const g = periksaSaringan(isian);
    setGalatIsian(g);
    if (g.dari !== undefined || g.sampai !== undefined) return;
    setTerapan(isian);
  };

  const aturUlang = (): void => {
    setGalatIsian({});
    setIsian(awal);
    setTerapan(awal);
  };

  const lanjut = async (): Promise<void> => {
    if (berikutnya === null || memuatLagi) return;
    setMemuatLagi(true);
    const h = await api.daftar(terapan, berikutnya);
    setMemuatLagi(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setItem((lama) => [...(lama ?? []), ...h.data.item]);
    setBerikutnya(h.data.berikutnya);
  };

  const ekspor = async (): Promise<void> => {
    if (mengekspor) return;
    setMengekspor(true);
    setGalatEkspor(null);
    setInfoEkspor(null);
    const h = await api.ekspor(terapan);
    setMengekspor(false);
    if (!h.ok) {
      setGalatEkspor(h);
      return;
    }
    (unduh ?? unduhDiPeramban)(h.data.filename, h.data.csv);
    setInfoEkspor(`${h.data.filename} diunduh (${String(h.data.row_count)} transaksi). Unduhan ini tercatat di audit log.`);
  };

  const belumDiterapkan = !samaSaringan(isian, terapan);
  const adaSimulasi = item?.some((t) => simulasi(t.gateway_provider)) ?? false;

  return (
    <Halaman
      judul="Laporan transaksi pasien"
      remah={<span>Keuangan</span>}
      samping={
        <Button
          variant="secondary"
          onClick={() => void ekspor()}
          loading={mengekspor}
          loadingLabel="Menyiapkan..."
          disabled={item === null || galat !== null}
        >
          Ekspor CSV
        </Button>
      }
      bantu="Pesanan pasien yang sudah dibayar, terbaru di atas. Nominal berasal dari harga yang dikunci saat pembayaran, bukan dari laporan payment gateway. Periode dan waktu dalam WIB."
    >
      <form onSubmit={terapkan} noValidate aria-label="Saring laporan transaksi">
        <div className="bo-filter-baris" role="group" aria-label="Saringan laporan">
          <TextField
            label="Dari tanggal"
            type="date"
            className="bo-filter"
            value={isian.dari}
            {...(galatIsian.dari === undefined ? {} : { error: galatIsian.dari })}
            onChange={(e) => {
              setIsian({ ...isian, dari: e.target.value });
            }}
          />
          <TextField
            label="Sampai tanggal"
            type="date"
            className="bo-filter"
            value={isian.sampai}
            {...(galatIsian.sampai === undefined ? {} : { error: galatIsian.sampai })}
            onChange={(e) => {
              setIsian({ ...isian, sampai: e.target.value });
            }}
          />
          {rekanan.length === 0 ? null : (
            <Pilihan
              label="Rekanan"
              nilai={isian.rekanan}
              semua="Semua rekanan"
              opsi={rekanan.map((r) => ({ v: r.id, l: r.nama }))}
              onUbah={(v) => {
                setIsian({ ...isian, rekanan: v });
              }}
            />
          )}
          <Pilihan
            label="Jenis layanan"
            nilai={isian.jenis}
            semua="Semua jenis"
            opsi={JENIS.map((j) => ({ v: j, l: labelJenisPesanan(j) }))}
            onUbah={(v) => {
              setIsian({ ...isian, jenis: v });
            }}
          />
          <Pilihan
            label="Status pesanan"
            nilai={isian.status}
            semua="Semua status"
            opsi={STATUS.map((s) => ({ v: s, l: labelStatusPesanan(s) }))}
            onUbah={(v) => {
              setIsian({ ...isian, status: v });
            }}
          />
          <div className="bo-aksi bo-filter-aksi">
            <Button type="submit" variant={belumDiterapkan ? "primary" : "secondary"}>
              Terapkan
            </Button>
            <Button type="button" variant="secondary" onClick={aturUlang}>
              Atur ulang
            </Button>
          </div>
        </div>
      </form>

      <section aria-label="Ringkasan hasil saringan" className="bo-ringkas-laporan">
        {galatRingkasan === null ? (
          ringkasan === null ? (
            <Card loading aria-label="Memuat ringkasan" />
          ) : (
            <>
              <div className="bo-ringkas bo-ringkas--4">
                <StatTile label="Transaksi" value={ringkasan.transaction_count.toLocaleString("id-ID")} detail="seluruh hasil saringan" />
                <StatTile label="Total dibayar pasien" value={<span className="bo-angka">{formatRupiah(ringkasan.total_idr)}</span>} />
                <StatTile label="Margin Ruang Sehat" value={<span className="bo-angka">{formatRupiah(ringkasan.margin_idr)}</span>} />
                <StatTile label="Bagian rekanan" value={<span className="bo-angka">{formatRupiah(ringkasan.partner_share_idr)}</span>} detail="setelah MDR QRIS" />
              </div>
              <p className="bo-sub bo-rincian-ringkas">
                Harga rekanan {formatRupiah(ringkasan.partner_price_idr)} · Biaya transaksi pasien{" "}
                {formatRupiah(ringkasan.transaction_fee_idr)} · MDR QRIS {formatRupiah(ringkasan.mdr_idr)}
              </p>
            </>
          )
        ) : (
          <Alert variant={galatRingkasan.terlaluBanyak ? "warning" : "danger"} title="Ringkasan tidak dapat ditampilkan">
            <PesanGalat galat={galatRingkasan} />
            {galatRingkasan.terlaluBanyak ? ` Daftar di bawah tetap dapat dibuka; ekspor juga dibatasi ${BATAS_BARIS_EKSPOR.toLocaleString("id-ID")} transaksi.` : ""}
          </Alert>
        )}
      </section>
      <p className="bo-sub">Ekspor CSV mengikuti saringan yang sedang diterapkan dan hanya untuk sub-peran Keuangan.</p>
      {galatEkspor === null ? null : (
        <Alert variant="danger" title="Ekspor gagal">
          <PesanGalat galat={galatEkspor} />
        </Alert>
      )}
      {infoEkspor === null ? null : (
        <Alert variant="success" title="Ekspor selesai">
          {infoEkspor}
        </Alert>
      )}

      <Alert variant="info" title="Belum tersedia di laporan ini">
        Pajak, refund, dan status pembagian dana dari payment gateway belum punya sumber data, jadi tidak ditampilkan. MDR
        QRIS dan biaya transaksi adalah nilai yang dikunci saat pembayaran, belum dicocokkan dengan laporan penyedia.
      </Alert>
      {adaSimulasi ? (
        <Alert variant="info" title="Mode simulasi">
          Server ini memakai DOKU simulasi untuk demo. Baris berlabel SIMULASI tidak menyangkut dana sungguhan.
        </Alert>
      ) : null}

      {galat === null ? null : (
        <Alert variant="danger" title="Laporan gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat laporan transaksi" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Tidak ada transaksi pada saringan ini</h2>
          <p>Ubah periode atau saringan. Pesanan yang belum dibayar atau kedaluwarsa tidak termasuk laporan.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel bo-tabel--transaksi rs-tabel-ringkas">
            <caption className="bo-sr">Transaksi pasien yang sudah dibayar, terbaru di atas</caption>
            <thead>
              <tr>
                <th scope="col" className="rs-kol-lebar">
                  Waktu bayar
                </th>
                <th scope="col">Pesanan</th>
                <th scope="col" className="rs-kol-lebar">
                  Metode
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Harga rekanan
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Margin
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Biaya metode
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Bagian rekanan
                </th>
                <th scope="col" className="bo-kanan">
                  Total dibayar
                </th>
              </tr>
            </thead>
            <tbody>
              {item.map((t) => {
                const w = waktuBayar(t.paid_at);
                const lencanaSimulasi = simulasi(t.gateway_provider) ? <Badge tone="info">SIMULASI</Badge> : null;
                return (
                  <tr key={t.order.order_id}>
                    <td className="bo-sel-waktu rs-kol-lebar">
                      {w.tanggal}
                      <span className="bo-sub">{w.jam}</span>
                    </td>
                    <th scope="row" className="bo-sel-pesanan">
                      <span className="bo-sel-ref bo-nomor-pesanan">{t.order.order_number}</span>
                      <span className="bo-sub">
                        {labelJenisPesanan(t.order.order_kind)} · {t.order.partner_name}
                      </span>
                      <span className="bo-sub">Status: {labelStatusPesanan(t.order.status)}</span>
                      <RingkasPonsel butir={ringkasPonsel(t, w, lencanaSimulasi)} />
                    </th>
                    <td className="bo-sel-metode rs-kol-lebar">
                      {labelMetode(t.payment_method_code)}
                      {lencanaSimulasi === null ? null : <> {lencanaSimulasi}</>}
                    </td>
                    <td className="bo-kanan rs-kol-lebar">
                      <span className="bo-angka">{formatRupiah(t.partner_price_idr)}</span>
                    </td>
                    <td className="bo-kanan rs-kol-lebar">
                      <span className="bo-angka">{formatRupiah(t.margin_idr)}</span>
                    </td>
                    <td className="bo-kanan bo-sel-biaya rs-kol-lebar">
                      <BiayaMetode t={t} />
                    </td>
                    <td className="bo-kanan rs-kol-lebar">
                      <span className="bo-angka">{formatRupiah(t.partner_share_idr)}</span>
                    </td>
                    <td className="bo-kanan bo-sel-total">
                      <strong className="bo-angka">{formatRupiah(t.total_idr)}</strong>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {berikutnya === null ? null : (
            <div className="bo-kaki-tabel">
              <span>{item.length.toLocaleString("id-ID")} transaksi dimuat</span>
              <Button variant="secondary" onClick={() => void lanjut()} loading={memuatLagi} loadingLabel="Memuat...">
                Muat lebih banyak
              </Button>
            </div>
          )}
        </div>
      )}
    </Halaman>
  );
}
