"use client";

import { Alert, Badge, Button, Card, Icon, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { buatKlienAudit, KODE_CSRF_DITOLAK, type Gagal, type KlienAudit } from "../../lib/audit/klien.ts";
import {
  FILTER_KOSONG,
  LABEL_AKTOR,
  LABEL_HASIL,
  URUTAN_EVENT,
  formatWaktuLokalWib,
  formatWibDetik,
  labelEvent,
  periksaFilter,
  type DetailAudit,
  type FilterAudit,
  type GalatFilter,
  type ItemAudit,
} from "../../lib/audit/model.ts";
import { LayarTanpaAksesAudit } from "./LayarTanpaAksesAudit.tsx";
import { Halaman } from "../Halaman.tsx";
import { useFokusPanelDetail } from "../useFokusPanelDetail.ts";
import { PesanGalat } from "../PesanGalat.tsx";

export interface PanelAuditLogProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienAudit;
  /** Hanya untuk test: menyimpan berkas hasil ekspor (bawaan: unduhan peramban lewat tautan sementara). */
  readonly simpanBerkas?: (nama: string, isi: Blob) => void;
}

/** Unduhan peramban: tautan objek sementara, dilepas segera setelah klik. */
function simpanKePeramban(nama: string, isi: Blob): void {
  const url = URL.createObjectURL(isi);
  const a = document.createElement("a");
  a.href = url;
  a.download = nama;
  document.body.append(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

function Isian({
  label,
  nilai,
  galat,
  bantu,
  type = "text",
  onUbah,
}: {
  label: string;
  nilai: string;
  galat?: string | undefined;
  bantu?: string;
  type?: "text" | "datetime-local";
  onUbah: (v: string) => void;
}) {
  const id = useId();
  const ket = bantu === undefined ? undefined : `${id}-bantu`;
  const err = galat === undefined ? undefined : `${id}-galat`;
  return (
    <div className="rs-field bo-filter">
      <label className="rs-field__label" htmlFor={id}>
        {label}
      </label>
      <input
        id={id}
        type={type}
        className="rs-field__input"
        value={nilai}
        autoComplete="off"
        spellCheck={false}
        aria-invalid={galat === undefined ? undefined : true}
        aria-describedby={[ket, err].filter(Boolean).join(" ") || undefined}
        onChange={(e) => { onUbah(e.target.value); }}
      />
      {bantu === undefined ? null : (
        <p id={ket} className="rs-field__hint">
          {bantu}
        </p>
      )}
      {galat === undefined ? null : (
        <p id={err} className="rs-field__error">
          <span aria-hidden="true" className="rs-field__error-icon">!</span>
          <span>{galat}</span>
        </p>
      )}
    </div>
  );
}

function Pilih({
  label,
  nilai,
  semua,
  opsi,
  onUbah,
}: {
  label: string;
  nilai: string;
  semua: string;
  opsi: readonly { v: string; l: string }[];
  onUbah: (v: string) => void;
}) {
  const id = useId();
  return (
    <div className="rs-field bo-filter">
      <label className="rs-field__label" htmlFor={id}>
        {label}
      </label>
      <select id={id} className="rs-field__input" value={nilai} onChange={(e) => { onUbah(e.target.value); }}>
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

const ada = (v: string | null | undefined): string => (v === null || v === undefined || v === "" ? "-" : v);

/** Aktor dan objek event sebagai satu teks (kolom Aktor dan Objek, juga ringkasan ponsel). */
const aktorTeks = (e: ItemAudit): string => `${LABEL_AKTOR[e.actor_type] ?? e.actor_type}${e.actor_roles.length === 0 ? "" : ` (${e.actor_roles.join(", ")})`}`;
const objekTeks = (e: ItemAudit): string => `${e.object_type}${e.object_id === null || e.object_id === undefined ? "" : ` · ${e.object_id}`}`;

function Nilai({ nilai }: { nilai: unknown }) {
  if (nilai === null || nilai === undefined) return <>-</>;
  return <pre className="bo-json">{JSON.stringify(nilai, null, 2)}</pre>;
}

/** Panel detail: semua field PRD §7.2 (nilai sudah termasking oleh API, PRD §7.3). Hanya baca. */
function PanelDetail({ d, onTutup }: { d: DetailAudit; onTutup: () => void }) {
  const aktor = d.actor_type === "account" ? `${ada(d.actor_account_type)}, ${ada(d.actor_account_id)}` : (LABEL_AKTOR[d.actor_type] ?? d.actor_type);
  return (
    <>
      <div className="bo-judul-baris">
        <h2>{labelEvent(d.event_code)}</h2>
        <Badge tone={d.outcome === "success" ? "success" : "danger"}>{LABEL_HASIL[d.outcome] ?? d.outcome}</Badge>
      </div>
      <dl className="bo-dl">
        <dt>ID event</dt>
        <dd data-testid="detail-event-id">{d.event_id}</dd>
        <dt>Nomor urut</dt>
        <dd>{d.seq}</dd>
        <dt>Waktu aksi</dt>
        <dd>{formatWibDetik(d.occurred_at)}</dd>
        <dt>Waktu tersimpan</dt>
        <dd>{formatWibDetik(d.recorded_at)}</dd>
        <dt>Aktor</dt>
        <dd>{aktor}</dd>
        <dt>Peran aktor</dt>
        <dd>{d.actor_roles.length === 0 ? "-" : d.actor_roles.join(", ")}</dd>
        <dt>Rekanan aktor</dt>
        <dd>{ada(d.actor_partner_id)}</dd>
        <dt>Aksi</dt>
        <dd>{d.action_name}</dd>
        <dt>Objek</dt>
        <dd>
          {d.object_type} &middot; {ada(d.object_id)}
          {d.object_version === null || d.object_version === undefined ? "" : ` (versi ${String(d.object_version)})`}
        </dd>
        <dt>Subjek data</dt>
        <dd>{d.subject_ids.length === 0 ? "-" : d.subject_ids.join(", ")}</dd>
        <dt>Perusahaan atau fasyankes</dt>
        <dd>{ada(d.tenant_id)}</dd>
        <dt>Komponen</dt>
        <dd>{d.source_component}</dd>
        <dt>Alamat IP</dt>
        <dd>{ada(d.source_ip)}</dd>
        <dt>Perangkat atau user agent</dt>
        <dd>{ada(d.user_agent)}</dd>
        <dt>Versi aplikasi</dt>
        <dd>{ada(d.app_version)}</dd>
        <dt>Hasil</dt>
        <dd>
          {LABEL_HASIL[d.outcome] ?? d.outcome}
          {d.outcome_reason_code === null || d.outcome_reason_code === undefined ? "" : ` (${d.outcome_reason_code})`}
        </dd>
        <dt>ID korelasi</dt>
        <dd>{d.correlation_id}</dd>
        {d.disclosure_recipient === null || d.disclosure_recipient === undefined ? null : (
          <>
            <dt>Penerima data</dt>
            <dd>
              {d.disclosure_recipient}
              {d.disclosure_data_categories.length === 0 ? "" : ` (${d.disclosure_data_categories.join(", ")})`}
            </dd>
          </>
        )}
        <dt>Field berubah</dt>
        <dd>{d.changed_fields.length === 0 ? "-" : d.changed_fields.join(", ")}</dd>
      </dl>
      <h3>Nilai sebelum</h3>
      <Nilai nilai={d.before_values} />
      <h3>Nilai sesudah</h3>
      <Nilai nilai={d.after_values} />
      <p className="bo-bantu">Nilai sensitif tampil termasking. Audit log hanya dapat dibaca: tidak dapat diubah atau dihapus.</p>
      <div className="bo-aksi">
        <Button variant="text" onClick={onTutup}>
          Tutup
        </Button>
      </div>
    </>
  );
}

/**
 * Ringkasan filter yang sedang DITERAPKAN pada tabel untuk tombol filter terlipat di ponsel (TD-2542, pola TD-2506):
 * label isian dan nilainya, urutan sama dengan isian; waktu dalam format tanggal Back Office (TD-2621). Kosong berarti
 * semua event.
 */
export function ringkasFilterAudit(f: FilterAudit): readonly string[] {
  const butir: readonly (readonly [string, string])[] = [
    ["Dari", f.dari === "" ? "" : formatWaktuLokalWib(f.dari)],
    ["Sampai", f.sampai === "" ? "" : formatWaktuLokalWib(f.sampai)],
    ["Aktor", f.aktor],
    ["Peran", f.peran],
    ["Event", f.jenisEvent === "" ? "" : labelEvent(f.jenisEvent)],
    ["Jenis objek", f.jenisObjek],
    ["ID objek", f.idObjek],
    ["Subjek data", f.subjek],
    ["Hasil", f.hasil === "" ? "" : (LABEL_HASIL[f.hasil] ?? f.hasil)],
    ["IP", f.ip],
  ];
  return butir.filter(([, v]) => v.trim() !== "").map(([l, v]) => `${l}: ${v.trim()}`);
}

/** Layar Audit Log (D-C10, US-1502): filter, tabel berhalaman urut terbaru, dan panel detail. Tanpa ubah atau hapus. */
export function PanelAuditLog({ csrfToken, klien, simpanBerkas = simpanKePeramban }: PanelAuditLogProps) {
  const api = useMemo(() => klien ?? buatKlienAudit(csrfToken), [klien, csrfToken]);
  const [isian, setIsian] = useState<FilterAudit>(FILTER_KOSONG);
  const [terapan, setTerapan] = useState<FilterAudit>(FILTER_KOSONG);
  const [galatIsian, setGalatIsian] = useState<GalatFilter>({});
  const [item, setItem] = useState<readonly ItemAudit[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [sinkron, setSinkron] = useState<string | null>(null);
  // Tombol ekspor hanya untuk Auditor (US-1503 AC2): tampil hanya bila API mengonfirmasi hak ekspor akun ini.
  const [bolehEkspor, setBolehEkspor] = useState(false);
  // Pemeriksaan hak ekspor yang gagal bukan karena sub-peran (429, 503, CSRF, sesi): tombol tetap tersembunyi, tetapi
  // pengguna diberi tahu dan dapat memeriksa ulang (TD-650). 403 sub-peran (mis. Super Admin) tetap tanpa pesan.
  const [galatHak, setGalatHak] = useState<Gagal | null>(null);
  const [memeriksaHak, setMemeriksaHak] = useState(false);
  const [mengekspor, setMengekspor] = useState(false);
  const [galatEkspor, setGalatEkspor] = useState<Gagal | null>(null);
  const [berhasilEkspor, setBerhasilEkspor] = useState(false);
  const [bukaId, setBukaId] = useState<string | null>(null);
  const [detail, setDetail] = useState<DetailAudit | null>(null);
  const [galatPanel, setGalatPanel] = useState<Gagal | null>(null);
  // Panel detail di bawah tabel (ponsel): digulir ke awal dan fokus ke judulnya setelah isi tiba (TD-2620, standar TD-2501).
  const panelRef = useFokusPanelDetail(detail !== null || galatPanel !== null ? bukaId : null);
  // Permintaan lama yang selesai belakangan tidak boleh menimpa hasil filter yang lebih baru.
  const urutan = useRef(0);
  // Sama untuk detail: membuka event B sebelum A selesai dimuat tidak boleh memunculkan detail A di bawah B (F-1).
  const urutanDetail = useRef(0);
  const judulId = useId();
  // Ponsel (TD-2542): sepuluh isian filter dilipat di balik satu tombol supaya tabel langsung terlihat; desktop selalu
  // terbuka. Tombol Cari, Atur ulang, dan Ekspor CSV tetap tampil saat terlipat (mencari ulang dan mengekspor filter
  // yang sedang diterapkan tidak perlu membuka isian).
  const [filterTerbuka, setFilterTerbuka] = useState(false);
  const idFilter = useId();

  const muat = useCallback(
    async (filter: FilterAudit, cursor?: string) => {
      const saya = ++urutan.current;
      setSibuk(true);
      const h = await api.daftar(filter, cursor);
      if (saya !== urutan.current) return;
      setSibuk(false);
      if (!h.ok) {
        setGalat(h);
        if (cursor === undefined) {
          setItem(null);
          setBerikut(null);
        }
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === undefined || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api],
  );

  const periksaHak = useCallback(async () => {
    setMemeriksaHak(true);
    const h = await api.bolehEkspor();
    setMemeriksaHak(false);
    setBolehEkspor(h.ok);
    setGalatHak(h.ok || (h.status === 403 && h.kode !== KODE_CSRF_DITOLAK) ? null : h);
  }, [api]);

  useEffect(() => {
    // API Audit log menerima paling banyak 2 permintaan bersamaan per akun (MAX_CONCURRENT_PER_ACCOUNT, review keamanan
    // L-1) dan menolak yang ketiga dengan 429 tanpa antre. Tiga permintaan awal sekaligus membuat salah satunya gagal
    // acak (tombol Ekspor CSV hilang untuk Auditor atau daftar gagal dimuat), jadi status sinkron diminta sesudahnya.
    void (async () => {
      await Promise.all([muat(FILTER_KOSONG), periksaHak()]);
      const h = await api.sinkron();
      if (h.ok) setSinkron(h.data.last_recorded_at ?? null);
    })();
  }, [api, muat, periksaHak]);

  if (galat?.status === 403 && galat.kode !== KODE_CSRF_DITOLAK) return <LayarTanpaAksesAudit />;

  const ubah = (k: keyof FilterAudit) => (v: string) => {
    setIsian((f) => ({ ...f, [k]: v }));
    setGalatIsian((g) => Object.fromEntries(Object.entries(g).filter(([n]) => n !== k)));
  };

  const cari = (e: SyntheticEvent) => {
    e.preventDefault();
    const g = periksaFilter(isian);
    setGalatIsian(g);
    if (Object.keys(g).length > 0) {
      // Isian salah tidak boleh tersembunyi di balik filter terlipat (ponsel): panel dibuka agar pesannya terlihat.
      setFilterTerbuka(true);
      return;
    }
    setTerapan(isian);
    urutanDetail.current++;
    setBukaId(null);
    setDetail(null);
    setGalatPanel(null);
    void muat(isian);
  };

  const aturUlang = () => {
    setIsian(FILTER_KOSONG);
    setTerapan(FILTER_KOSONG);
    setGalatIsian({});
    urutanDetail.current++;
    setBukaId(null);
    setDetail(null);
    setGalatPanel(null);
    void muat(FILTER_KOSONG);
  };

  const ekspor = async () => {
    setMengekspor(true);
    setGalatEkspor(null);
    setBerhasilEkspor(false);
    // Yang diekspor adalah filter yang sedang diterapkan pada tabel, bukan isian yang belum dicari.
    const h = await api.ekspor(terapan);
    setMengekspor(false);
    if (!h.ok) {
      setGalatEkspor(h);
      return;
    }
    simpanBerkas(h.data.nama, h.data.isi);
    setBerhasilEkspor(true);
  };

  const tutupPanel = () => {
    // Isi detail dibuang dari memori saat panel ditutup; permintaan detail yang masih jalan dibatalkan hasilnya.
    urutanDetail.current++;
    setBukaId(null);
    setDetail(null);
    setGalatPanel(null);
  };

  const buka = async (id: string) => {
    const saya = ++urutanDetail.current;
    setBukaId(id);
    setDetail(null);
    setGalatPanel(null);
    const h = await api.detail(id);
    if (saya !== urutanDetail.current) return;
    if (!h.ok) {
      setGalatPanel(h);
      return;
    }
    setDetail(h.data);
  };

  const ringkasTerapan = ringkasFilterAudit(terapan);

  return (
    <Halaman
      judul="Audit log" judulId={judulId}
      bantu={
        <>
          Hanya baca, urut dari event terbaru. Semua waktu dalam WIB dan nilai sensitif termasking. Event dari aksi yang baru
          terjadi dapat muncul setelah beberapa saat.
          {sinkron === null ? null : <> Event terakhir tersinkron: <strong>{formatWibDetik(sinkron)}</strong>.</>}
        </>
      }
    >
      <form onSubmit={cari} aria-labelledby={judulId} noValidate>
        <button
          type="button"
          className="bo-filter-lipat"
          aria-expanded={filterTerbuka}
          aria-controls={idFilter}
          onClick={() => { setFilterTerbuka((b) => !b); }}
        >
          <span className="bo-filter-lipat__teks">
            <strong>Filter</strong>
            <span className="bo-sub">{ringkasTerapan.length === 0 ? "Semua event" : ringkasTerapan.join(" · ")}</span>
          </span>
          <Icon name="chevron_right" size={20} className="bo-filter-lipat__panah" />
        </button>
        <div id={idFilter} className="bo-filter-baris bo-filter-baris--lipat" data-terbuka={filterTerbuka ? "" : undefined} role="group" aria-label="Saring audit log">
          <Isian label="Dari (WIB)" type="datetime-local" nilai={isian.dari} galat={galatIsian.dari} onUbah={ubah("dari")} />
          <Isian label="Sampai (WIB)" type="datetime-local" nilai={isian.sampai} galat={galatIsian.sampai} onUbah={ubah("sampai")} />
          <Isian label="ID akun aktor" nilai={isian.aktor} galat={galatIsian.aktor} onUbah={ubah("aktor")} />
          <Isian label="Peran aktor" bantu="Misalnya verifier atau auditor" nilai={isian.peran} galat={galatIsian.peran} onUbah={ubah("peran")} />
          <Pilih
            label="Jenis event"
            nilai={isian.jenisEvent}
            semua="Semua"
            opsi={URUTAN_EVENT.map((v) => ({ v, l: labelEvent(v) }))}
            onUbah={ubah("jenisEvent")}
          />
          <Isian label="Jenis objek" nilai={isian.jenisObjek} galat={galatIsian.jenisObjek} onUbah={ubah("jenisObjek")} />
          <Isian label="ID objek" nilai={isian.idObjek} galat={galatIsian.idObjek} onUbah={ubah("idObjek")} />
          <Isian label="ID subjek data" nilai={isian.subjek} galat={galatIsian.subjek} onUbah={ubah("subjek")} />
          <Pilih
            label="Hasil"
            nilai={isian.hasil}
            semua="Semua"
            opsi={[
              { v: "success", l: "Sukses" },
              { v: "failure", l: "Gagal" },
            ]}
            onUbah={ubah("hasil")}
          />
          <Isian label="Alamat IP" nilai={isian.ip} galat={galatIsian.ip} onUbah={ubah("ip")} />
        </div>
        <div className="bo-aksi">
          <Button type="submit" variant="primary" loading={sibuk}>
            Cari
          </Button>
          <Button type="button" variant="secondary" onClick={aturUlang}>
            Atur ulang
          </Button>
          {bolehEkspor ? (
            <Button type="button" variant="secondary" loading={mengekspor} onClick={() => void ekspor()}>
              Ekspor CSV
            </Button>
          ) : null}
        </div>
      </form>
      {bolehEkspor ? (
        <p className="bo-bantu">
          Ekspor CSV memuat hasil filter yang sedang diterapkan, dengan nilai sensitif termasking. Setiap ekspor tercatat di audit log.
        </p>
      ) : null}
      {galatHak === null ? null : (
        <Alert variant="warning" title="Hak ekspor belum dapat diperiksa">
          <PesanGalat galat={galatHak}> Tombol Ekspor CSV tampil setelah hak ekspor akun Anda terkonfirmasi.</PesanGalat>
          <div className="bo-aksi bo-aksi--peringatan">
            <Button type="button" variant="secondary" loading={memeriksaHak} onClick={() => void periksaHak()}>
              Periksa lagi
            </Button>
          </div>
        </Alert>
      )}
      {galatEkspor === null ? null : (
        <Alert variant="danger" title="Ekspor gagal">
          <PesanGalat galat={galatEkspor} />
        </Alert>
      )}
      {berhasilEkspor ? (
        <Alert variant="success" title="Ekspor selesai">
          Berkas CSV diunduh. Peristiwa ekspor sudah tercatat.
        </Alert>
      ) : null}
      {galat === null ? null : (
        <Alert variant="danger" title="Audit log gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {/* Tanpa detail terbuka tabel memakai seluruh lebar (TD-651); kolom detail hanya ada saat sebuah event dibuka. */}
      <div className={bukaId === null ? "bo-verif bo-verif--tunggal" : "bo-verif"}>
        <section aria-label="Hasil audit log" className="bo-verif-antrean">
          {item === null && galat === null ? (
            <Card loading aria-label="Memuat audit log" />
          ) : item !== null && item.length === 0 ? (
            <Card>
              <h2>Tidak ada event</h2>
              <p>
                {JSON.stringify(terapan) === JSON.stringify(FILTER_KOSONG)
                  ? "Belum ada event audit tercatat."
                  : "Tidak ada event yang cocok dengan filter ini."}
              </p>
            </Card>
          ) : item === null ? null : (
            <div className="bo-tabel-bungkus">
              <table className="bo-tabel rs-tabel-ringkas">
                <caption className="bo-sr">Audit log, terbaru lebih dulu</caption>
                <thead>
                  <tr>
                    <th scope="col" className="rs-kol-lebar">
                      Waktu (WIB)
                    </th>
                    <th scope="col">Event</th>
                    <th scope="col" className="rs-kol-lebar">
                      Aktor
                    </th>
                    <th scope="col" className="rs-kol-lebar">
                      Objek
                    </th>
                    <th scope="col">Hasil</th>
                    <th scope="col" className="rs-kol-lebar">
                      Alamat IP
                    </th>
                    <th scope="col">Aksi</th>
                  </tr>
                </thead>
                <tbody>
                  {item.map((e) => (
                    <tr key={e.event_id} aria-selected={e.event_id === bukaId}>
                      <td className="rs-kol-lebar">{formatWibDetik(e.occurred_at)}</td>
                      <th scope="row">
                        {labelEvent(e.event_code)}
                        <RingkasPonsel
                          butir={[
                            { label: "Waktu", nilai: formatWibDetik(e.occurred_at) },
                            { label: "IP", nilai: ada(e.source_ip) },
                            { label: "Aktor", nilai: aktorTeks(e), penuh: true },
                            { label: "Objek", nilai: objekTeks(e), penuh: true },
                          ]}
                        />
                      </th>
                      <td className="rs-kol-lebar">{aktorTeks(e)}</td>
                      <td className="rs-kol-lebar">{objekTeks(e)}</td>
                      <td>
                        <Badge tone={e.outcome === "success" ? "success" : "danger"}>{LABEL_HASIL[e.outcome] ?? e.outcome}</Badge>
                      </td>
                      <td className="rs-kol-lebar">{ada(e.source_ip)}</td>
                      <td>
                        <Button variant="secondary" onClick={() => void buka(e.event_id)}>
                          Lihat
                          <span className="bo-sr"> detail event {labelEvent(e.event_code)}</span>
                        </Button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {berikut === null ? null : (
                <Button variant="secondary" loading={sibuk} onClick={() => void muat(terapan, berikut)}>
                  Muat lebih banyak
                </Button>
              )}
            </div>
          )}
        </section>

        {bukaId === null ? null : (
          <section ref={panelRef} aria-label="Detail event" className="bo-verif-detail">
            {detail === null && galatPanel === null ? <Card loading aria-label="Memuat detail" /> : null}
            {galatPanel === null ? null : (
              <Alert variant="danger" title="Detail gagal dimuat">
                <PesanGalat galat={galatPanel} />
              </Alert>
            )}
            {detail === null ? (
              galatPanel === null ? null : (
                <div className="bo-aksi">
                  <Button variant="text" onClick={tutupPanel}>
                    Tutup
                  </Button>
                </div>
              )
            ) : (
              <PanelDetail d={detail} onTutup={tutupPanel} />
            )}
          </section>
        )}
      </div>
    </Halaman>
  );
}
