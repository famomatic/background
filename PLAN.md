# Hillview — 동적 배경화면 프로젝트 계획

> 언덕 위에서 도시를 내려다보는 만화풍 동적 배경화면.
> 해는 실제 시간과 위치에 맞춰 움직이고, 도시 불빛은 시스템 오디오에 반응한다.
> 1차 타깃은 Windows, 구조는 처음부터 멀티플랫폼을 전제로 설계한다.

이 문서는 Claude Code에 넘겨 구현을 진행하기 위한 계획서다. **P0부터 순서대로** 진행하고, 단계마다 완료 기준을 확인한 뒤 다음 단계로 넘어간다.

---

## 1. 목표와 범위

### 만드는 것
- 배경화면 선택기가 없는, **단일 장면 전용** 동적 배경화면 프로그램
- 장면: 언덕(전경) → 도시(중경) → 산(원경) → 하늘
- 그림체: 만화/애니메이션 배경풍 (단색 면, 단계 음영, 외곽선)
- **모든 그래픽은 코드로 생성** (이미지 에셋 없음). 생성 로직은 CPU, 그리기는 전부 셰이더
- 멀티모니터: 복제 / 분할 / 파노라마 모드, 하늘(구름, 해)은 항상 모니터 간에 이어짐

### 만들지 않는 것 (현재 범위 밖)
- 배경화면 마켓, 선택기, 편집기 GUI
- 마우스 상호작용
- HDR 출력 (추후 검토)

---

## 2. 기술 스택

| 영역 | 선택 | 비고 |
|---|---|---|
| 언어 | Rust (stable) | |
| 렌더링 | `wgpu` | Win: DX12, mac: Metal, Linux: Vulkan |
| 창/이벤트 | `winit` | 임베딩은 플랫폼 레이어에서 raw handle로 처리 |
| 셰이더 | WGSL | 개발 모드에서 핫 리로드 |
| Win32 | `windows` 크레이트 | 바탕화면 임베딩, 모니터 열거, 전체화면 감지 |
| 오디오 캡처 | Win: WASAPI loopback (`cpal` 또는 직접 구현) | mac/Linux는 §8 참고 |
| FFT | `realfft` | |
| 설정 | `serde` + `toml`, 핫 리로드는 `notify` | |
| 트레이 | `tray-icon` | |
| 시간 | `chrono` | |
| 난수 | 시드 고정 RNG (`rand_pcg` 등) | 같은 시드 → 같은 도시 |
| 디버그 UI | `egui` (개발 모드 전용, feature flag) | 릴리스 빌드에서 제외 |

---

## 3. 저장소 구조

```
hillview/
├─ Cargo.toml              # workspace
├─ crates/
│  ├─ core/                # 플랫폼 독립 로직
│  │  ├─ config.rs         # 설정 스키마, 로드, 핫 리로드
│  │  ├─ sun.rs            # 태양/달 위치 계산
│  │  ├─ audio_analysis.rs # FFT, 대역 분리, 엔벨로프, 무음 감지
│  │  ├─ layout.rs         # 모니터 레이아웃 모델, 하늘 공간 매핑
│  │  ├─ accent.rs         # 장면 → OS 강조색 산출 (§15)
│  │  └─ integration.rs    # 외부 프로그램 연동 trait, Astur 어댑터 (§16)
│  ├─ worldgen/            # 절차적 장면 생성 (결정적)
│  │  ├─ city.rs           # 건물 배치, 밀도 감쇠, 랜드마크
│  │  ├─ terrain.rs        # 산 능선, 언덕, 항구/해안선
│  │  └─ framing.rs        # 화면 가장자리 프레임 요소 (나무, 전봇대)
│  ├─ render/              # wgpu 렌더러
│  │  ├─ bake.rs           # 지상 G-buffer 베이킹
│  │  ├─ lighting.rs       # 저빈도 조명 패스
│  │  ├─ frame.rs          # 매 프레임 합성 (하늘, 구름, 발광, 블룸)
│  │  └─ shaders.rs        # WGSL 로딩, 핫 리로드
│  ├─ platform/            # 플랫폼 추상화 + 구현
│  │  ├─ lib.rs            # trait 정의
│  │  ├─ windows/
│  │  ├─ macos/
│  │  └─ linux/
│  └─ app/                 # 바이너리: 이벤트 루프, 트레이, 프리뷰 모드
├─ shaders/                # *.wgsl
├─ layouts/                # 프리뷰용 가상 모니터 레이아웃 예시
└─ config.example.toml
```

### 플랫폼 trait (초안)

```rust
pub struct MonitorInfo {
    pub id: MonitorId,          // 재연결해도 유지되는 ID (장치 경로/EDID 기반)
    pub rect_px: RectI,         // 가상 데스크톱 좌표
    pub scale: f32,             // DPI 배율
    pub physical_mm: Option<(f32, f32)>, // EDID, 없으면 DPI로 추정
    pub refresh_hz: f32,
    pub is_primary: bool,
}

pub trait DesktopHost {
    fn monitors(&self) -> Vec<MonitorInfo>;
    /// 렌더 창을 해당 모니터의 바탕화면 레이어에 붙인다
    fn attach(&mut self, monitor: &MonitorId, window: &winit::window::Window) -> Result<()>;
    /// 해당 모니터가 전체화면 앱 등으로 가려졌는지
    fn is_occluded(&self, monitor: &MonitorId) -> bool;
    /// 모니터 변경, 탐색기 재시작 등 이벤트
    fn poll_events(&mut self) -> Vec<HostEvent>;
}

pub trait AccentSink {
    /// OS 강조색을 설정한다. 성공 시 되돌리기 위한 이전 값을 반환
    fn apply(&mut self, accent: Rgb8) -> Result<AccentBackup>;
    /// 시작 전 상태로 복원 (종료, 기능 끔, 크래시 복구 시)
    fn restore(&mut self, backup: &AccentBackup) -> Result<()>;
}

pub trait AudioCapture {
    /// 시스템 출력(loopback)을 모노 f32 샘플로 링 버퍼에 넣는다
    fn start(&mut self, sink: ringbuf::Producer<f32>) -> Result<SampleRate>;
    fn stop(&mut self);
}
```

---

## 4. 렌더링 파이프라인

핵심 원칙: **셰이더로 전부 그리되, 매 프레임 다시 그리지 않는다.**
요소를 변화 빈도에 따라 3단계로 나눈다.

### 4.1 베이킹 패스 — 거의 안 변하는 것
- 실행 시점: 시작, 해상도/모니터 변경, 시드/모드 변경 시
- 대상: 산 능선, 도시, 언덕, 프레임 요소 (모니터별 지상 구도)
- 방식: `worldgen`이 만든 도형 목록(건물 프리즘, 능선 폴리라인 등)을 인스턴싱으로 래스터화
- 출력 (모니터별 G-buffer):

| 텍스처 | 포맷 | 내용 |
|---|---|---|
| material | R8Uint | 재질 ID (건물 외벽/지붕/언덕/산/물/나무…) |
| depth | R16Float | 깊이 밴드 (대기 원근감, 외곽선용) |
| normal | RG8Snorm | 2D 면 방향 (왼쪽면/오른쪽면/지붕/지면) |
| emissive | RG8Unorm | R: 창문 마스크, G: 창문별 랜덤 ID (깜빡임 그룹, 점등 순서) |

- 외곽선: depth/material 경계 검출로 베이킹 시점에 생성

### 4.2 조명 패스 — 천천히 변하는 것
- 실행 시점: 태양 고도가 일정 값(예: 0.1°) 이상 바뀌었을 때, 또는 5초마다
- 입력: G-buffer + 태양 방향 + 하늘 앰비언트 색
- 처리:
  - 툰 램프 (2~3단계 음영), 태양 방위에 따라 왼쪽면/오른쪽면 중 밝은 쪽 결정
  - 림 라이트: 해를 향한 실루엣 가장자리
  - 대기 원근감: 깊이 밴드별로 하늘색과 섞고 채도 감소
  - 시간대 색 온도 (낮: 중성, 골든아워: 주황, 블루아워: 청보라)
- 출력: 모니터별 `lit_ground` 텍스처

### 4.3 프레임 패스 — 매 프레임
1. **하늘**: 태양 고도로 인덱싱하는 하늘 램프 LUT 기반 그라데이션 + 태양 원반 + 달 + 별
2. **구름**: 공유 하늘 공간 좌표 기반 노이즈 구름, 단계 음영, 태양 방향 림. 모니터 경계를 넘어 이동
3. **지상 합성**: `lit_ground` 위에 창문 발광 추가 (오디오 반응)
4. **빛줄기**: 골든아워에 태양 방향 god rays (저해상도)
5. **블룸**: 발광 버퍼에서 dual Kawase 다운/업샘플 (1/2 → 1/16 해상도), 강도는 오디오와 시간대로 조절
6. **도시 글로우**: 밤에 도시 위로 빛 공해 안개
7. **전경 움직임**: 언덕 풀 흔들림 (전경 마스크에 UV 왜곡)
8. **톤 매핑 + 컬러 그레이딩**

### 4.4 성능 목표
- 기본 30fps, 설정으로 60fps
- 중급 GPU, 1440p 2대 기준 GPU 사용률 5% 이하 목표
- 블룸, god rays는 저해상도에서 처리
- 일시정지 조건 (모니터별):
  - 해당 모니터에서 전체화면 앱 실행 중
  - 세션 잠금, 화면 꺼짐
- 배터리 모드에서는 15fps
- 일시정지 중에는 GPU 작업 0 (마지막 프레임 유지)

---

## 5. 태양과 시간 동기화

- 입력: 위도, 경도 (설정), 시스템 시각과 시간대
- 알고리즘: NOAA 간이식 (적위, 균시차 → 고도, 방위각). 오프라인 동작
- 달: 위치 + 위상 계산 (위상에 맞는 달 모양)
- 시간대 구간 (태양 고도 기준):

| 구간 | 고도 | 비고 |
|---|---|---|
| 밤 | < -18° | 별 최대 |
| 천문 박명 | -18° ~ -12° | |
| 항해 박명 | -12° ~ -6° | 블루아워, 창문 대부분 점등 |
| 시민 박명 | -6° ~ 0° | 창문 점등 시작 |
| 골든아워 | 0° ~ 6° | god rays, 강한 림 라이트 |
| 낮 | > 6° | |

- 하늘 색: 위 구간별 팔레트 키프레임을 보간한 LUT. 키프레임은 설정 파일에서 수정 가능
- 장면 방향: `view_azimuth` (예: 남쪽 180°를 바라봄 → 해가 왼쪽에서 떠서 오른쪽으로 짐)
- 태양 화면 위치: `(azimuth - view_azimuth) / horizontal_fov`로 하늘 공간 x좌표, 고도로 y좌표. 화면 밖이어도 조명 방향에는 반영
- 창문 점등: 창문별 랜덤 ID와 박명 진행도를 비교해 하나씩 켜짐. 새벽에는 반대로 하나씩 꺼짐

---

## 6. 오디오 반응

### 6.1 분석 (core/audio_analysis.rs)
- 캡처 스레드 → 링 버퍼 → 분석 스레드 (렌더 스레드와 분리)
- 2048 샘플 Hann 윈도우, 50% 오버랩, `realfft`
- 로그 간격 8~16개 대역으로 묶음
- 대역별 엔벨로프: attack 약 10ms, release 약 300ms
- 자동 게인: 최근 수 초간 최대값으로 정규화 (볼륨과 무관하게 일정한 반응)
- 무음 감지: 일정 시간 임계값 이하이면 idle 상태로 전환, 반응을 부드럽게 0으로
- (선택) 스펙트럼 플럭스 기반 비트 감지
- 결과는 uniform buffer로 GPU에 전달

### 6.2 매핑
| 대역 | 효과 |
|---|---|
| 저음 | 블룸 강도와 반경 펄스 |
| 중음 | 창문 불빛 깜빡임 (창문 랜덤 ID로 그룹을 나눠 대역에 배정) |
| 고음 | 반짝이, 별 깜빡임 |

- 반응 세기에 **어두움 정도를 곱함**: 낮에는 은은하게, 밤에 가장 강하게
- 무음일 때는 잔잔한 기본 애니메이션 유지

---

## 7. 멀티모니터

### 7.1 기본 구조
- **모니터마다 창(서피스) 하나**. DPI, 해상도, 주사율이 달라도 각각 처리
- 태양 계산, 오디오 분석, 월드 생성은 한 번만 하고 모든 모니터가 공유
- 하늘과 땅을 분리:
  - **하늘 레이어** (해, 달, 별, 구름): 항상 하나의 공유 공간
  - **땅 레이어** (산, 도시, 언덕): 모드에 따라 모니터별 독립 구도 또는 이어짐

### 7.2 모드

| `ground_mode` | 설명 | 용도 |
|---|---|---|
| `duplicate` | 모든 모니터에 같은 도시 (화면 비율에 맞게 구도 조정) | 기본 |
| `split` | 같은 시드의 다른 구역 (예: 주 모니터 도심, 서브 항구 지구) | 모니터가 떨어져 있을 때 |
| `panorama` | 땅까지 하나로 이어짐, 원통형 투영 | 모니터가 붙어 있을 때 |

하늘은 모든 모드에서 이어진다. 복제 모드에서도 구름은 한 모니터에서 빠져나가 다음 모니터로 들어온다.

### 7.3 독립 구도 (duplicate / split)
- 도심을 모니터 중앙에 두고, 밀도가 바깥쪽으로 줄어듦 (도심 → 주거지 → 교외)
- **양 끝을 닫음**: 모니터마다 한쪽은 항구/바다, 한쪽은 언덕 능선 (`edge_left`, `edge_right`로 지정)
- 가장자리 프레임 요소 (나무, 전봇대와 전선)로 액자 느낌
- 결과: 모니터가 멀리 떨어져 있어도 도시가 잘려 보이지 않음

### 7.4 하늘 공간 매핑
- 모든 모니터를 물리 크기(cm) 기준 레이아웃 평면에 배치
- `sky_gap`:
  - `ignore` (기본): 모니터 사이 가로 간격을 없애고 압축한 레이아웃 사용 → 구름이 바로 다음 모니터에 나타남
  - `physical`: 실제 간격 반영 → 간격만큼 안 보이다가 나타남
- 구름은 전체 하늘 폭 안에서 바람 방향으로 이동하고 끝에서 반대쪽으로 순환

### 7.5 위아래 배치
- 모니터를 "열" 단위로 묶고, 각 열에서 가장 아래 모니터만 땅을 그림
- 그 위 모니터는 하늘만 표시. 높은 고도의 해, 달, 별이 위 모니터에 나타남
- 지평선 높이는 열의 맨 아래 모니터 기준 비율로 지정

### 7.6 파노라마 모드
- 인접한 모니터들의 물리 영역 전체를 하나의 원통형 투영 화면으로 취급
- 수직선은 기울지 않고 지평선은 곧게 유지
- 도심 앵커는 주 모니터 중앙 (설정으로 이동 가능)
- 베젤 두께만큼 영역을 빼서 창틀 너머로 이어지는 것처럼 보이게 함

### 7.7 모니터 정보
- 위치, 크기는 OS에서 자동 감지, 설정 파일로 덮어쓰기 가능
- 물리 크기: EDID, 실패하면 DPI로 추정, 설정으로 직접 지정 가능
- 연결/해제/해상도 변경 시 해당 모니터만 다시 베이킹

---

## 8. 플랫폼별 구현

### 8.1 Windows (1차 타깃)
- **바탕화면 임베딩**:
  1. `Progman` 창을 찾아 `0x052C` 메시지 전송 → `WorkerW` 생성 유도
  2. 기존 방식: `SHELLDLL_DefView`를 가진 창 다음의 `WorkerW`를 찾아 렌더 창을 자식으로 `SetParent`
  3. **Windows 11 24H2 이상은 창 계층이 바뀜** (WorkerW가 Progman의 자식이 됨). 두 구조를 모두 감지해서 처리
  4. 참고 구현: Lively Wallpaper (오픈소스)
- 모니터별 자식 창은 가상 데스크톱 원점 기준 상대 좌표로 배치 (원점이 음수일 수 있음)
- Per-Monitor DPI Awareness v2
- `WM_DISPLAYCHANGE` → 모니터 재구성
- `TaskbarCreated` 등록 메시지 → 탐색기 재시작 감지, 다시 임베딩
- 전체화면 감지: 포그라운드 창이 모니터 영역을 덮는지 + `SHQueryUserNotificationState`
- 오디오: WASAPI loopback (출력 장치 기준, 기본 장치 변경 시 재연결)
- 자동 시작: 레지스트리 `Run` 키 (트레이 메뉴에서 토글)

### 8.2 macOS (후순위)
- 창 레벨 `kCGDesktopWindowLevel`, `canJoinAllSpaces | stationary | ignoresCycle`, 마우스 이벤트 무시
- 모니터마다 창 하나 (Spaces 대응)
- 오디오: Core Audio process tap (macOS 14.2+) 또는 ScreenCaptureKit (화면 기록 권한 필요)

### 8.3 Linux (후순위)
- X11: `_NET_WM_WINDOW_TYPE_DESKTOP`
- Wayland: `wlr-layer-shell` background 레이어 (KDE, Hyprland, Sway). GNOME은 미지원 → 문서에 명시
- 오디오: PipeWire / PulseAudio monitor source

---

## 9. 설정 파일

`%APPDATA%/hillview/config.toml` (mac/Linux는 각 OS 표준 경로). 저장하면 핫 리로드.

```toml
[location]
latitude = 37.5665
longitude = 126.9780
# timezone은 시스템 값 사용

[scene]
seed = 42
view_azimuth = 180        # 바라보는 방향 (도). 180 = 남쪽
horizontal_fov = 120      # 하늘 공간 전체가 덮는 시야각 (도)
horizon = 0.45            # 땅 있는 모니터에서 지평선 높이 (아래에서 비율)
wind = 1.0                # 구름 속도 배율, 음수면 반대 방향

[display]
ground_mode = "duplicate" # duplicate | split | panorama
sky_gap = "ignore"        # ignore | physical
fps = 30
battery_fps = 15

[audio]
enabled = true
sensitivity = 1.0
day_reaction = 0.3        # 낮 시간 반응 세기 배율

[[monitor]]
id = "auto:primary"       # auto:primary, auto:secondary 또는 실제 MonitorId
# 아래는 선택 항목. 비우면 OS 값 사용
# pos_cm = [0, 0]
# size_cm = [60, 34]
# bezel_cm = 0.8
edge_left = "ridge"       # ridge | harbor | auto
edge_right = "harbor"
district = "downtown"     # split 모드에서만: downtown | harbor | residential | auto

[[monitor]]
id = "auto:secondary"
edge_left = "harbor"
edge_right = "ridge"
district = "harbor"

[os_accent]                # §15. 기본 꺼짐 (시스템 설정을 바꾸므로 명시적으로 켠다)
enabled = false
source = "sky"            # sky | sun | fixed
min_interval_sec = 300    # 최소 갱신 간격
min_delta_e = 6.0         # 이 값 미만의 색 변화는 무시
lightness_range = [0.35, 0.75]  # 흰 글씨 대비 확보용 밝기 제한
restore_on_exit = true

[integration.astur]        # §16. 2단계 선택 연동. Astur가 감지될 때만 동작
enabled = false
rsb_accent = false        # RSB 상태바 강조색을 장면 색에 맞춤 (RSB 사용 시)
# Astur 쪽에서도 ipc_enabled = true 여야 함

[debug]
time_override = ""       # 예: "2026-12-05T17:20:00+09:00"
time_scale = 1.0          # 600이면 1초에 10분
```

---

## 10. 개발 모드

실제 바탕화면 대신 일반 창에서 개발한다. **바탕화면 임베딩 전까지 모든 작업은 이 모드로 진행.**

```
hillview --preview --layout layouts/two-far.toml
```

- 창 하나 안에 가상 모니터 여러 개를 레이아웃 파일대로 배치해서 렌더링 (간격, 위아래 배치 테스트 가능)
- 단축키:
  - `[` `]`: 시간 배속 조절, `T`: 시간 직접 입력
  - `M`: ground_mode 순환, `G`: sky_gap 토글
  - `A`: 가짜 오디오 (사인파 스윕 / WAV 파일 재생) 토글
  - `R`: 시드 재생성
  - `F1`: egui 디버그 패널 (fps, 패스별 GPU 시간, 태양 고도/방위, 오디오 대역 그래프)
- WGSL, 설정 파일 핫 리로드

레이아웃 예시:
- `layouts/single.toml`: 모니터 1대
- `layouts/two-far.toml`: 가로로 멀리 떨어진 2대 (사용자 실제 환경)
- `layouts/two-adjacent.toml`: 붙어 있는 2대 (파노라마 테스트)
- `layouts/stacked.toml`: 위아래 배치
- `layouts/mixed-dpi.toml`: 해상도/DPI가 다른 2대

---

## 11. 단계별 진행

### P0. 뼈대 + 임베딩 검증
- workspace, wgpu 초기화, 프리뷰 모드 (가상 모니터 레이아웃 로드)
- 셰이더 핫 리로드, 설정 로드
- **임베딩 스파이크**: 단색 화면을 Windows 바탕화면 뒤에 붙이는 최소 코드 (24H2 포함). 가장 위험한 부분이라 먼저 검증
- ✅ 완료 기준: 프리뷰에서 가상 모니터 2개가 각각 다른 색으로 표시됨 / 실제 바탕화면 아이콘 뒤에 단색 창이 보임

### P1. 하늘
- 태양/달 계산, 하늘 LUT, 태양 원반, 달 위상, 별
- 공유 하늘 공간, 구름 (모니터 간 이동, sky_gap 두 모드)
- ✅ 완료 기준: 시간 배속으로 24시간 돌렸을 때 색 변화가 자연스러움 / 구름이 two-far 레이아웃에서 모니터를 건너감 / stacked 레이아웃에서 위 모니터에 하늘만 보임

### P2. 지상 생성 + 베이킹 + 조명
- worldgen: 능선, 언덕, 도시 (밀도 감쇠, 랜드마크), 가장자리 닫기, 프레임 요소
- G-buffer 베이킹, 외곽선
- 조명 패스: 툰 램프, 림 라이트, 대기 원근감, 색 온도
- duplicate / split 모드
- ✅ 완료 기준: 같은 시드는 항상 같은 도시 / 모니터마다 양 끝이 항구나 능선으로 닫힘 / 해 방향에 따라 건물 밝은 면이 바뀜

### P3. 밤 + 발광
- 창문 점등/소등 진행, 발광 버퍼, 블룸, 도시 글로우, god rays
- ✅ 완료 기준: 해 질 녘에 창문이 하나씩 켜지고 블루아워에 대부분 켜짐 / 블룸이 번쩍이지 않고 부드러움

### P4. 오디오
- WASAPI loopback, 분석 스레드, 엔벨로프, 자동 게인, 무음 처리
- 대역 → 효과 매핑, 시간대별 반응 세기
- ✅ 완료 기준: 음악 재생 시 저음에 블룸이 뛰고 중음에 창문이 깜빡임 / 볼륨을 바꿔도 반응 세기가 비슷함 / 정지하면 부드럽게 잦아듦

### P5. Windows 완성
- 모니터별 자식 창 임베딩, DPI, 핫플러그, 탐색기 재시작 대응
- 모니터별 전체화면 감지 일시정지, 잠금/화면 꺼짐/배터리 처리
- 트레이 (일시정지, 설정 파일 열기, 자동 시작, 종료)
- ✅ 완료 기준: 하루 종일 켜 둬도 안정적 / 게임 실행 시 해당 모니터 GPU 사용 0 / 모니터를 뽑았다 꽂아도 복구됨

### P6. 파노라마 + 다듬기
- 원통형 투영, 베젤 보정, 도심 앵커
- 아트 다듬기: 팔레트, 외곽선 두께, 풀 흔들림, 디테일
- 성능 측정과 최적화
- ✅ 완료 기준: two-adjacent 레이아웃에서 도시가 끊김 없이 이어짐 / §4.4 성능 목표 달성

### P5.5. OS 강조색 동기화 (§15)
- `accent.rs`: 하늘 램프에서 대표색 산출, 밝기 제한, 변화량 임계, 갱신 간격 제한
- Windows `AccentSink` 구현, 원래 값 백업과 복원 (종료, 기능 끔, 비정상 종료 후 다음 실행 시)
- 프리뷰: egui 패널에 산출된 강조색 표시, 실제 OS 적용은 프리뷰에서 기본 비활성
- ✅ 완료 기준: 시간 배속 시 강조색이 부드럽게 변하되 갱신 횟수가 제한 간격을 넘지 않음 / 종료하면 원래 강조색으로 복원 / 기능을 끄면 OS 값을 건드리지 않음

### P5.6. Astur 연동 (§16)
- 1단계: Astur와 공존 검증 (바탕화면 캡처, 배경화면 교체 충돌, 전체화면 오탐) → §16.3
- 2단계: 감지 후에만 동작하는 선택 연동 → §16.4. YASB API 프로토콜 확인 후 범위 확정
- ✅ 완료 기준: Astur를 함께 실행해도 배경과 워크스페이스 전환 애니메이션이 깨지지 않음 / Astur가 없거나 IPC가 꺼져 있어도 Hillview가 정상 동작

### P7. macOS / Linux
- §8.2, §8.3 구현
- 강조색 동기화의 mac/Linux 구현 가능 여부는 이때 조사 (§15.5)

---

## 12. 아트 디렉션

- 애니메이션 배경풍: 깨끗한 단색 면, 2~3단계 음영, 얇은 외곽선 (원경일수록 옅게)
- 하늘이 주인공: 그라데이션과 구름 색이 분위기를 결정
- 대비 포인트: 골든아워의 주황 림 라이트와 그림자 쪽 청보라
- 밤: 남색 하늘 + 따뜻한 창문 불빛 + 도시 위 은은한 안개 빛
- 깊이: 원경으로 갈수록 하늘색과 섞이고 채도가 떨어짐
- 전경 언덕은 어둡게 눌러서 시선이 도시로 가게
- 팔레트와 램프는 모두 설정/상수로 분리해서 쉽게 조정

---

## 13. 위험 요소

| 위험 | 대응 |
|---|---|
| Windows 버전별 바탕화면 창 구조 변경 (특히 24H2) | P0에서 먼저 검증, 두 경로 모두 구현, Lively 참고 |
| 탐색기 재시작 시 창 분리 | `TaskbarCreated` 감지 후 다시 임베딩 |
| WASAPI 장치 변경/독점 모드 | 기본 장치 변경 감지 후 재연결, 실패 시 오디오 반응 없이 계속 동작 |
| 모니터 경계에서 구름 이음매 | 하늘은 반드시 공유 좌표로만 샘플링, 모니터 로컬 좌표 사용 금지 |
| 블룸 깜빡임 | 엔벨로프 + 시간적 스무딩, 블룸 임계값을 부드럽게 |
| 상주 시 GPU/배터리 소모 | 3단계 파이프라인, fps 제한, 일시정지 조건 |
| 절차적 도시가 단조로움 | 랜드마크, 구역별 건물 스타일, 강/도로 같은 유도선 추가 |
| 강조색 적용 방식이 비공식이라 Windows 업데이트로 깨질 수 있음 | 기본 꺼짐, 실패 시 조용히 비활성, P5.5에서 24H2 포함 실기 검증 |
| 강조색이 자주 바뀌면 시스템 UI가 깜빡이거나 거슬림 | 최소 갱신 간격, 색 변화 임계, 부드러운 보간 후 계단식 갱신 |
| 비정상 종료 시 강조색이 장면 색으로 남음 | 백업을 디스크에 저장, 다음 실행 때 먼저 복원 |
| Astur의 바탕화면 캡처(`PrintWindow`)가 Hillview 창과 충돌 | P5.6 1단계에서 실기 검증, 어댑터 격리, 미감지 시 완전 무동작 |

---

## 14. 사용자 환경 메모

- 주 사용 환경: Windows, 모니터 2대가 **가로로 멀리 떨어져 있음**
- 원하는 기본 동작: 땅은 모니터별 독립 구도 (`duplicate` 또는 `split`), 하늘과 구름은 이어짐 (`sky_gap = "ignore"`), 모니터마다 양 끝을 항구나 능선으로 닫기
- 위아래 배치 시 위 모니터는 하늘만 표시

---

## 15. OS 강조색 동기화 (장면 → OS)

배경화면의 현재 색을 Windows 강조색(accent color)에 반영한다. 방향은 **Hillview → OS**이다. 사용자 시스템 설정을 바꾸므로 기본은 꺼짐이고, 항상 원래 값으로 되돌릴 수 있어야 한다.

### 15.1 색 산출 (core/accent.rs)
- GPU 결과를 읽어 오지 않고 **CPU에서 같은 하늘 램프 LUT와 태양 고도로 계산**한다 (readback 지연과 동기화 비용 회피)
- `source`:
  - `sky`: 지평선 근처 하늘색 (장면의 가장 큰 색 면)
  - `sun`: 태양/달 색 (골든아워에는 주황, 밤에는 달빛)
  - `fixed`: 설정 고정색
- 후처리: OKLCH로 변환해 밝기를 `lightness_range`로 제한, 채도 하한 적용 (흰 글씨 대비 확보, 밤에도 너무 어둡지 않게)

### 15.2 갱신 정책
- Astur/RSB의 `system` 팔레트는 Windows 강조색을 따르므로 이 기능만으로 함께 바뀐다 (§16.2). Astur는 강조색 변경 시 창 테두리 재적용을 하므로 잦은 갱신은 피한다
- 변화량(ΔE)이 `min_delta_e` 이상이고 마지막 적용 후 `min_interval_sec`가 지났을 때만 적용
- 그 사이에는 목표색만 부드럽게 보간해 두고 OS에는 보내지 않음
- 일시정지(전체화면 앱, 잠금, 화면 꺼짐) 중에는 갱신하지 않음

### 15.3 Windows 구현 (platform/windows/accent.rs)
- 강조색은 HKCU 레지스트리(`...\Explorer\Accent`의 `AccentColorMenu`, `StartColorMenu`, `...\DWM`의 `AccentColor`, `ColorizationColor` 등)에 기록하고 `WM_SETTINGCHANGE`(`ImmersiveColorSet`)를 브로드캐스트하는 방식을 후보로 한다
- **이 방식은 문서화되지 않았고 Windows 버전에 따라 다를 수 있다.** P5.5 시작 시 Windows 11 24H2 포함 실기에서 어떤 키가 필요한지 먼저 확인한다
- 시스템의 "배경에서 강조색 자동 선택" 옵션이 켜져 있으면 충돌하므로, 적용 전 상태를 기록하고 충돌 시 사용자에게 알린다
- 적용 전 값을 `%APPDATA%/hillview/accent_backup.toml`에 저장 → 정상 종료, 기능 끔, 다음 실행 시 비정상 종료 감지 때 복원

### 15.4 사용자 제어
- 트레이 메뉴: 강조색 동기화 켜기/끄기, 지금 원래 색으로 복원
- 프리뷰 모드는 산출색만 표시하고 OS는 건드리지 않음 (`--apply-accent`를 줄 때만 적용)

### 15.5 다른 OS
- macOS, Linux는 앱이 임의로 시스템 강조색을 바꾸는 공식 방법이 없거나 제한적일 수 있어 P7에서 조사. 불가하면 해당 OS에서는 기능 비활성

---

## 16. Astur 연동 (선택 기능)

Astur 저장소(`Page011/Astur`, 3.0)를 직접 클론해서 확인한 내용이다. 확인하지 못한 항목은 "미확인"으로 표시했다.

### 16.1 Astur는 무엇인가
- Windows 10/11용 **타일링 윈도우 매니저** (Rust, Apache-2.0). 상태바 RSB가 함께 제공됨
- **플러그인/확장 시스템은 없다.** 연동은 아래 외부 인터페이스를 통해서만 가능하다.

### 16.2 사용 가능한 연동 지점 (코드에서 확인)
| 지점 | 내용 | 비고 |
|---|---|---|
| IPC 파이프 | `\\.\pipe\<ipc_pipe>` (기본 `astur`), 한 줄 텍스트 명령 (`switch N`, `layout …`, `status`, `reload`, `help` 등) | **기본 꺼짐** (`ipc_enabled = false`). 현재 사용자만 접근. `launch`는 별도 옵트인. **명령만 받고 이벤트 구독은 없음.** `status`는 창 개수 정도만 반환 |
| YASB용 워크스페이스 API | GlazeWM 호환, IPv4 루프백 포트 (`yasb_enabled`, `yasb_port`) | 워크스페이스 이벤트를 받을 수 있을 가능성. **프로토콜은 미확인** |
| RSB 설정 명령 | `rsb settings set color.accent #rrggbb`, RSB 파이프 | 상태바 강조색을 프로그램에서 변경 가능. RSB를 쓸 때만 해당 |
| `system` 팔레트 | Astur/RSB가 Windows 강조색을 따라감 | §15와 자동으로 맞물림 |

### 16.3 Hillview와 부딪히는 지점
1. **바탕화면 창 캡처**: Astur는 워크스페이스 전환 애니메이션을 위해 바탕화면 창(`WorkerW`/`Progman`)을 `0x052C`로 유도한 뒤 `PrintWindow`로 캡처한다. Hillview도 같은 창에 임베딩하므로 **GPU로 그린 자식 창이 캡처에 나오는지(검은 화면, 이전 프레임 등) 실기 확인이 필요**하다. 문제가 있으면 사용자에게 `workspace_anim = off`를 안내하거나 대안을 찾는다
2. **배경화면 교체**: Astur의 `wallpaper_dir`, `workspace_wallpapers`는 `SPI_SETDESKWALLPAPER`로 정지 배경을 바꾼다. 기본값은 비어 있어 충돌하지 않지만, 설정되어 있으면 Hillview와 함께 쓸 수 없음을 문서화한다
3. **전체화면 감지**: Astur의 monocle 등으로 창이 모니터를 덮으면 §8.1 전체화면 감지가 일시정지를 걸 수 있다. 의도된 동작이지만 오탐 여부를 확인한다
4. **강조색 변경의 부작용**: Astur는 시스템 강조색 변경 시 Electron 앱 창 테두리가 덮어써지는 경쟁 상황을 따로 처리한다 (`BorderRecheck`). §15의 갱신 간격 제한이 필수인 근거

### 16.4 연동 수준 (제안)
- **1단계, 공존 (필수)**: 위 충돌 지점 확인과 문서화. Astur를 감지해도 아무것도 보내지 않음
- **2단계, 선택 연동**: Astur 감지(IPC 파이프 연결 가능 여부, 설정 `ipc_enabled`) 후에만 동작
  - Hillview → Astur: 필요하면 `rsb settings set color.accent`로 상태바 강조색을 장면 색에 맞춤 (§15의 OS 강조색과 별개로 선택). RSB 사용 시에만
  - Astur → Hillview: 워크스페이스 전환 이벤트 (YASB API 프로토콜 확인 후 결정). 사용 예는 미정
- Astur가 없거나, IPC가 꺼져 있거나, 버전이 다르면 **아무 일도 하지 않는다**

### 16.5 구현 구조 (core/integration.rs)

```rust
pub trait Integration {
    fn name(&self) -> &str;
    fn detect(&mut self) -> Support;     // Supported(version) | Unsupported | Absent
    fn start(&mut self, ctx: &IntegrationCtx) -> Result<()>;
    fn publish(&mut self, state: &SceneState);
    fn poll(&mut self) -> Vec<IntegrationEvent>;
    fn stop(&mut self);
}
```
- Windows 전용 어댑터이므로 `platform/windows/` 아래에 둔다. 다른 OS는 `Absent`
- 테스트는 가짜 파이프 서버(mock)로 한다

### 16.6 남은 확인 사항
- [ ] YASB 워크스페이스 API 프로토콜과 이벤트 종류
- [ ] 바탕화면 캡처(`PrintWindow`)에서 Hillview 창이 어떻게 보이는지 (Windows 실기, 24H2 포함)
- [ ] Astur 버전 감지 방법 (`status` 응답에 버전이 없음)
- [ ] 2단계에서 실제로 필요한 연동이 무엇인지 (사용자 결정)
