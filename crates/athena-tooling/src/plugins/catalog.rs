use super::{Adapter, Plugin};
use crate::digest;
use athena_core::engineering::{
    Manifest, OutputFile, Permission, PluginPin, Resources, RuntimeKind, SurfaceKind, Tool,
    SCHEMA_VERSION,
};
use serde_json::{json, Value};
use std::sync::LazyLock;

pub(super) const PYTHON_BOOTSTRAP: &[u8] = include_bytes!("python/bootstrap.py");

pub(super) static PLUGINS: LazyLock<Vec<Plugin>> = LazyLock::new(|| {
    vec![
        scientific(),
        biomedical(),
        ngspice(),
        kicad(),
        cadquery(),
        simulation(),
        machine_learning(),
        pytorch(),
    ]
});

fn object(fields: Value) -> Value {
    let required: Vec<_> = fields
        .as_object()
        .expect("object properties")
        .keys()
        .collect();
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}

fn bounded_number(minimum: f64, maximum: f64) -> Value {
    json!({"type":"number","minimum":minimum,"maximum":maximum})
}

fn integer(minimum: u64, maximum: u64) -> Value {
    json!({"type":"integer","minimum":minimum,"maximum":maximum})
}

fn array(items: Value, min_items: usize, max_items: usize) -> Value {
    json!({"type":"array","items":items,"minItems":min_items,"maxItems":max_items})
}

fn number() -> Value {
    json!({"type":"number"})
}

fn string() -> Value {
    json!({"type":"string","minLength":1,"maxLength":128})
}

fn measurements() -> Value {
    array(number(), 1, 32)
}

fn matrix() -> Value {
    array(array(bounded_number(-1e9, 1e9), 1, 32), 1, 32)
}

fn file(name: &str, media_type: &str, surface: SurfaceKind) -> OutputFile {
    OutputFile {
        name: name.into(),
        media_type: media_type.into(),
        surface,
    }
}

fn tool(
    id: &str,
    description: &str,
    input: Option<&str>,
    fields: Value,
    results: Value,
    outputs: Vec<OutputFile>,
    verification: &[&str],
) -> Tool {
    let mut permissions = vec![Permission::LocalProcess, Permission::PublishProjectArtifact];
    if input.is_some() {
        permissions.push(Permission::ReadProjectArtifact);
    }
    Tool {
        id: id.into(),
        description: description.into(),
        input_schema: object(fields),
        output_schema: object(results),
        input_media_type: input.map(str::to_owned),
        outputs,
        permissions,
        resources: Resources {
            cpu_threads: 1,
            memory_mib: 3072,
            gpu_required: false,
            timeout_ms: 45_000,
        },
        verification: verification.iter().map(|method| (*method).into()).collect(),
    }
}

struct PythonPack {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    category: &'static str,
    direct_dependencies: &'static str,
    lock: &'static str,
    worker: &'static [u8],
    modules: &'static [&'static str],
}

impl PythonPack {
    fn plugin(self, tools: Vec<Tool>) -> Plugin {
        self.plugin_on(tools, &["linux", "macos"], &["x86_64", "aarch64"])
    }

    fn plugin_on(self, tools: Vec<Tool>, platforms: &[&str], architectures: &[&str]) -> Plugin {
        let dependencies = self
            .direct_dependencies
            .lines()
            .map(|line| {
                let (name, version) = line.split_once("==").expect("pinned package");
                (name.to_owned(), version.to_owned())
            })
            .collect();
        let manifest = Manifest {
            schema_version: SCHEMA_VERSION,
            plugin: PluginPin {id: self.id.into(), version:"1.0.0".into(), sha256: String::new()},
            name: self.name.into(),
            description: self.description.into(),
            category: self.category.into(),
            publisher: "Athena".into(),
            license: "See Athena LICENSE and the separately installed package licenses".into(),
            platforms: platforms.iter().map(|s| (*s).into()).collect(),
            architectures: architectures.iter().map(|s| (*s).into()).collect(),
            runtime: RuntimeKind::ManagedPython,
            runtime_requirements: vec!["CPython 3.12".into(), "Linux libseccomp or macOS sandbox-exec".into(), "CPU".into()],
            dependencies,
            executable_discovery: "Operator-selected CPython executable at installation; project-workspace virtual environment thereafter".into(),
            installation: "First-party hash-pinned wheels installed on explicit approval".into(),
            associated_skills: vec!["athena-reproducible-computation".into()],
            tools,
        };
        let adapter = Adapter::Python(super::managed::Package {
            lock: self.lock,
            worker: self.worker,
            modules: self.modules,
        });
        let mut plugin = Plugin { manifest, adapter };
        let identity = json!({
            "manifest":plugin.manifest,
            "bootstrap":digest(PYTHON_BOOTSTRAP),
            "shared":super::managed::shared_digest(),
            "worker":digest(self.worker),
            "lock":digest(self.lock.as_bytes()),
            "modules":self.modules,
        });
        plugin.manifest.plugin.sha256 = digest(identity.to_string().as_bytes());
        plugin
    }
}

fn scientific() -> Plugin {
    let plot = || file("figure.png", "image/png", SurfaceKind::Chart);
    let series = || file("series.csv", "text/csv", SurfaceKind::DataTable);
    let benchmark = tool(
        "benchmark",
        "Run reproducible NumPy, SciPy and SymPy reference calculations and publish a Matplotlib FFT figure.",
        None,
        json!({}),
        json!({
            "matrix":matrix(),"odeFinal":number(),"fftPeakHz":number(),"mean":number(),
            "sampleStd":number(),"derivative":string(),"integral":string(),
            "derivativeLatex":string(),"integralLatex":string()
        }),
        vec![series(), plot()],
        &["Hand-computed matrix and sample moments", "Analytic exponential", "Known FFT bin", "Symbolic identity"],
    );
    let multiply = tool(
        "matrix_multiply",
        "Multiply two bounded numerical matrices with NumPy.",
        None,
        json!({"left":matrix(),"right":matrix()}),
        json!({"product":matrix_output()}),
        vec![],
        &["Explicit scalar dot products"],
    );
    let decay = tool(
        "solve_decay",
        "Solve dy/dt = -rate*y with SciPy and compare it to the analytic solution.",
        None,
        json!({"rate":bounded_number(0.001,30.0),"initial":bounded_number(-1e6,1e6),"durationSeconds":bounded_number(0.001,30.0)}),
        json!({"finalValue":number(),"finalTimeSeconds":number()}),
        vec![series(), plot()],
        &["Analytic exponential, maximum absolute error"],
    );
    let polynomial = tool(
        "polynomial_calculus",
        "Differentiate and integrate ascending coefficients using SymPy.",
        None,
        json!({"coefficients":array(integer_signed(),1,12)}),
        json!({"derivative":expression(),"integral":expression(),"derivativeLatex": expression(),"integralLatex":expression()}),
        vec![],
        &["Coefficient identity for the derivative and integral"],
    );
    let csv = tool(
        "summarize_csv",
        "Compute numeric CSV summary and missing value counts with Pandas and compare with Polars.",
        Some("text/csv"),
        json!({"column":string()}),
        json!({"rows":integer(1,100_000),"finiteCount":integer(1,100_000),"missingCount":integer(0,100_000),
            "mean":number(),"sampleStd":number(),"min":number(),"max":number()}),
        vec![],
        &["Independent Polars reduction"],
    );
    let fft = tool(
        "signal_spectrum", "Analyze a CSV channel or selected sample range with SciPy FFT; sampling rate and unit are required.", Some("text/csv"),
        signal_fields(),
        json!({"peakHz":number(),"samplingHz":number(),"samples":integer(16,100_000),"unit":string()}),
        vec![file("series.csv", "text/csv", SurfaceKind::ScientificSignal), plot()],
        &["Time-domain and frequency-domain energy (Parseval)"],
    );
    let plot_xy = tool(
        "plot_csv",
        "Plot two finite numeric CSV columns using stated axis units and scale.",
        Some("text/csv"),
        json!({"xColumn":string(),"yColumn":string(),"xUnit":string(),"yUnit":string(),
            "xScale":{"type":"string","enum":["linear","log"]}}),
        json!({"points":integer(2,20000),"xMinimum":number(),"xMaximum":number()}),
        vec![plot()],
        &["Matplotlib line data count matches the pinned CSV observations"],
    );
    PythonPack {
        id: "scientific-python",
        name: "Scientific Computing",
        description: "Bounded numerical, symbolic and CSV analysis.",
        category: "Scientific Computing",
        direct_dependencies: include_str!("python/scientific.in"),
        lock: include_str!("python/scientific.lock"),
        worker: include_bytes!("python/scientific.py"),
        modules: &["numpy", "scipy", "sympy", "pandas", "matplotlib", "polars"],
    }
    .plugin(vec![
        benchmark, multiply, decay, polynomial, csv, fft, plot_xy,
    ])
}

fn signal_fields() -> Value {
    json!({
        "column":string(), "unit":string(), "samplingHz":bounded_number(0.001,1e7),
        "timeOriginSeconds":bounded_number(-1e12,1e12),
        "startSample":integer(0,99_999), "endSample":integer(16,100_000)
    })
}

fn integer_signed() -> Value {
    json!({"type":"integer","minimum":-1_000_000,"maximum":1_000_000})
}

fn expression() -> Value {
    json!({"type":"string","minLength":1,"maxLength":1024})
}

fn matrix_output() -> Value {
    array(measurements(), 1, 32)
}

fn biomedical() -> Plugin {
    let signal = || file("signal.csv", "text/csv", SurfaceKind::ScientificSignal);
    PythonPack {
        id:"biomedical-python", name:"Biomedical Signals and Imaging",
        description:"Local research analysis of bounded physiological signals and NIfTI images.",
        category:"Biomedical Engineering", direct_dependencies:include_str!("python/biomedical.in"),
        lock:include_str!("python/biomedical.lock"), worker:include_bytes!("python/biomedical.py"),
        modules:&["numpy","scipy","neurokit2","mne","wfdb","nibabel"],
    }.plugin(vec![
        tool("ecg_benchmark", "Estimate heart rate from a generated reference ECG using NeuroKit2.", None,
            json!({"bpm":bounded_number(50.0,120.0)}),
            json!({"estimatedBpm":number(),"samplingHz":number(),"peaks":integer(2,64)}),
            vec![signal()], &["Heart rate of synthetic reference"]),
        tool("emg_features", "Clean one project EMG CSV channel with NeuroKit2 and compute RMS and frequency features with SciPy.",
            Some("text/csv"), signal_fields(),
            json!({"rms":number(),"peakHz":number(),"samplingHz":number(),"samples":integer(64,100_000),"unit":string(),
                "filter":object(json!({"family":string(),"order":integer(4,4),"highPassHz":number(),
                    "forwardBackward":{"type":"boolean"},"detrendOrder":integer(0,0)}))}),
            vec![signal()], &["Independent time-domain RMS calculation"]),
        tool("eeg_psd", "Measure the dominant frequency of an EEG CSV channel using MNE Welch PSD.",
            Some("text/csv"), signal_fields(),
            json!({"peakHz":number(),"samplingHz":number(),"samples":integer(16,100_000),"unit":string()}),
            vec![signal()], &["Independent discrete Fourier peak, one Welch bin tolerance"]),
        tool("wfdb_benchmark", "Round-trip a generated two-channel reference record through WFDB with annotations.", None,
            json!({}), json!({"samplingHz":number(),"samples":integer(1,100_000),"channels":array(string(),2,2),"annotations":integer(1,64)}),
            vec![signal()], &["Exact annotation indices and quantized sample tolerance"]),
        tool("nifti_slice", "Read a project NIfTI volume and publish a selected axial slice and its metadata.",
            Some("application/x-nifti"), json!({"index":integer(0,511)}),
            json!({"shape":array(integer(1,512),3,3),"voxelSize":array(number(),3,3),"index":integer(0,511),
                "sliceMean":number(),"spaceUnit":string(),"timeUnit":string()}),
            vec![file("slice.png","image/png",SurfaceKind::MedicalImaging)], &["Independent sum/count mean"]),
    ])
}

fn cadquery() -> Plugin {
    PythonPack {
        id:"cadquery", name:"CadQuery", description:"Parametric solid modeling and measured STEP/STL export.",
        category:"Mechanical & CAD", direct_dependencies:include_str!("python/cadquery.in"),
        lock:include_str!("python/cadquery.lock"), worker:include_bytes!("python/cadquery.py"),
        modules:&["cadquery"],
    }.plugin(vec![tool("drilled_block","Build a parametric block with a through-hole and reopen the STEP solid.", None,
        json!({"lengthMm":bounded_number(0.1,1000.0),"widthMm":bounded_number(0.1,1000.0),
            "heightMm":bounded_number(0.1,1000.0),"diameterMm":bounded_number(0.1,1000.0)}),
        json!({"volumeMm3":number(),"reopenedVolumeMm3":number(),"surfaceAreaMm2":number(),"dimensionsMm":measurements()}),
        vec![file("part.step","model/step",SurfaceKind::Cad3d),file("part.stl","model/stl",SurfaceKind::Cad3d)],
        &["Analytic drilled volume", "STEP reopened solid volume"])])
}

fn ngspice() -> Plugin {
    let mut rc = tool(
        "rc_analysis",
        "Run bounded ngspice DC, AC and transient analyses of an RC low-pass circuit.",
        None,
        json!({"resistanceOhms":bounded_number(10.0,1e7),"capacitanceFarads":bounded_number(1e-10,1e-3)}),
        json!({"cutoffHz":number(),"timeConstantSeconds":number(),"acPoints":integer(128,130),
            "transientPoints":integer(700,2000),"dcPoints":integer(11,11),"operatingPointVolts":number()}),
        vec![
            file("bode.csv", "text/csv", SurfaceKind::Circuit),
            file("transient.csv", "text/csv", SurfaceKind::ScientificSignal),
            file("dc.csv", "text/csv", SurfaceKind::DataTable),
            file("circuit.cir", "text/plain", SurfaceKind::Circuit),
        ],
        &[
            "Closed-form complex gain and phase",
            "Analytic capacitor charging curve",
            "DC transfer and operating point",
        ],
    );
    rc.resources.timeout_ms = 20_000;
    rc.resources.memory_mib = 1024;
    let mut manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        plugin: PluginPin {
            id: "ngspice".into(),
            version: "1.0.0".into(),
            sha256: String::new(),
        },
        name: "ngspice".into(),
        description: "Typed circuit simulation with analytic verification.".into(),
        category: "Electronics & PCB".into(),
        publisher: "Athena".into(),
        license: "See Athena LICENSE and the separately installed ngspice license".into(),
        platforms: vec!["linux".into(), "macos".into()],
        architectures: vec!["x86_64".into(), "aarch64".into()],
        runtime: RuntimeKind::LocalProcess,
        runtime_requirements: vec![
            "ngspice".into(),
            "Linux prlimit or macOS sandbox-exec".into(),
        ],
        dependencies: Default::default(),
        executable_discovery:
            "Supported system locations or an operator-selected absolute executable".into(),
        installation: "Register an installed ngspice binary and pin its SHA-256".into(),
        associated_skills: vec!["athena-reproducible-computation".into()],
        tools: vec![rc],
    };
    manifest.plugin.sha256 = digest(
        json!({"manifest":manifest,"adapter":digest(include_bytes!("ngspice.rs"))})
            .to_string()
            .as_bytes(),
    );
    Plugin {
        manifest,
        adapter: Adapter::Local(super::local::Program::Ngspice),
    }
}

fn simulation() -> Plugin {
    PythonPack {
        id:"gmsh-scipy", name:"Gmsh, scikit-fem and SciPy", description:"Bounded meshes, elasticity and steady conduction.",
        category:"FEM / CFD / Physics", direct_dependencies:include_str!("python/simulation.in"),
        lock:include_str!("python/simulation.lock"), worker:include_bytes!("python/simulation.py"),
        modules:&["gmsh","numpy","scipy","skfem","meshio"],
    }.plugin(vec![
        tool("mesh_step","Mesh one pinned STEP part with Gmsh and measure tetrahedral quality.", Some("model/step"),
            json!({"sizeMm":bounded_number(2.0,500.0)}),
            json!({"nodes":integer(1,500_000),"elements":integer(1,500_000),"minimumQuality":number()}),
            vec![file("mesh.msh","application/x-gmsh",SurfaceKind::Mesh)], &["Positive signed inverse condition number"]),
        tool("steady_heat_rod","Solve a one-dimensional steady conduction reference with SciPy sparse linear algebra.", None,
            json!({"leftCelsius":bounded_number(-200.0,1000.0),"rightCelsius":bounded_number(-200.0,1000.0),"nodes":integer(3,1000)}),
            json!({"maximumAbsoluteError":number(),"nodes":integer(3,1000)}),
            vec![file("temperature.csv","text/csv",SurfaceKind::ScientificField)], &["Analytic linear temperature field"]),
        tool("uniaxial_elasticity","Solve linear elastic displacement on a project tetrahedral mesh using scikit-fem.",
            Some("application/x-gmsh"),
            json!({"youngModulusMpa":bounded_number(1.0,1e6),"poissonRatio":bounded_number(0.01,0.45),
                "strain":bounded_number(0.000001,0.01)}),
            json!({"nodes":integer(4,25000),"elements":integer(1,100000),"peakDisplacementMm":number(),
                "meanAxialStressMpa":number(),"maximumAxialStressErrorMpa":number()}),
            vec![file("field.vtu","application/vnd.vtk",SurfaceKind::ScientificField)],
            &["Analytic affine displacement and uniaxial stress", "Free-degree-of-freedom residual"]),
    ])
}

fn machine_learning() -> Plugin {
    PythonPack {
        id:"scikit-learn", name:"scikit-learn", description:"Reproducible local baseline classification and held-out evaluation.",
        category:"AI & Machine Learning", direct_dependencies:include_str!("python/machine-learning.in"),
        lock:include_str!("python/machine-learning.lock"), worker:include_bytes!("python/machine_learning.py"),
        modules:&["numpy","sklearn"],
    }.plugin(vec![tool("iris_baseline","Train a scaled logistic regression on the bundled Iris dataset and score an untouched stratified split.", None,
        json!({"seed":integer(0,4294967295)}),
        json!({"testAccuracy":number(),"validationAccuracy":number(),"trainSamples":integer(1,150),
            "validationSamples":integer(1,150),"testSamples":integer(1,150),"datasetSha256":string(),"seed":integer(0,4294967295)}),
        vec![file("confusion.csv","text/csv",SurfaceKind::TrainingDashboard)],
        &["Validation and test split disjointness", "Independent confusion-matrix accuracy"])])
}

fn pytorch() -> Plugin {
    PythonPack {
        id:"pytorch-cpu", name:"PyTorch CPU", description:"Reproducible CPU neural-network training with an independent held-out split.",
        category:"AI & Machine Learning", direct_dependencies:"numpy==2.3.5\nscikit-learn==1.8.0\ntorch==2.9.1+cpu\n",
        lock:include_str!("python/pytorch.lock"), worker:include_bytes!("python/pytorch.py"),
        modules:&["numpy","sklearn","torch"],
    }.plugin_on(vec![tool("iris_neural_network",
        "Train a deterministic, CPU-only two-layer PyTorch classifier and publish per-epoch validation metrics.",None,
        json!({"seed":integer(0,4294967295),"epochs":integer(1,100)}),
        json!({"testAccuracy":number(),"validationAccuracy":number(),"trainSamples":integer(1,150),
            "validationSamples":integer(1,150),"testSamples":integer(1,150),"datasetSha256":string(),
            "seed":integer(0,4294967295),"epochs":integer(1,100)}),
        vec![file("training.csv","text/csv",SurfaceKind::TrainingDashboard),
            file("confusion.csv","text/csv",SurfaceKind::TrainingDashboard),
            file("model.json","application/json",SurfaceKind::Json)],
        &["Distinct training, validation and test rows", "Independent confusion-matrix accuracy"])],
        &["linux"], &["x86_64"])
}

fn kicad() -> Plugin {
    let checks = [
        (
            "pcb_drc",
            "Run KiCad design-rule checks on a pinned board document.",
            "application/x-kicad-pcb",
        ),
        (
            "schematic_erc",
            "Run KiCad electrical-rule checks on a pinned schematic.",
            "application/x-kicad-schematic",
        ),
    ];
    let tools = checks
        .into_iter()
        .map(|(id, description, media_type)| {
            let mut recipe = tool(
                id,
                description,
                Some(media_type),
                json!({}),
                json!({"violations":integer(0,500_000),"rulesPassed":{"type":"boolean"}}),
                vec![file("rules.json", "application/json", SurfaceKind::Circuit)],
                &["Actual KiCad report and CLI exit disposition"],
            );
            recipe.resources.memory_mib = 1024;
            recipe.resources.timeout_ms = 20_000;
            recipe
        })
        .collect();
    let mut manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        plugin: PluginPin {
            id: "kicad".into(),
            version: "1.0.0".into(),
            sha256: String::new(),
        },
        name: "KiCad".into(),
        description: "Project-frozen KiCad circuit rule checks.".into(),
        category: "Electronics & PCB".into(),
        publisher: "Athena".into(),
        license: "See Athena LICENSE and the separately installed KiCad license".into(),
        platforms: vec!["linux".into(), "macos".into()],
        architectures: vec!["x86_64".into(), "aarch64".into()],
        runtime: RuntimeKind::LocalProcess,
        runtime_requirements: vec![
            "KiCad CLI with v1 JSON rule reports".into(),
            "Linux prlimit or macOS sandbox-exec".into(),
        ],
        dependencies: Default::default(),
        executable_discovery:
            "Supported system locations or an operator-selected absolute executable".into(),
        installation: "Register the installed KiCad CLI and pin its SHA-256".into(),
        associated_skills: vec!["athena-reproducible-computation".into()],
        tools,
    };
    manifest.plugin.sha256 = digest(
        json!({"manifest":manifest,"adapter":digest(include_bytes!("kicad.rs"))})
            .to_string()
            .as_bytes(),
    );
    Plugin {
        manifest,
        adapter: Adapter::Local(super::local::Program::KiCad),
    }
}
