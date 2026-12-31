//! Curated prelude of everyday guest and actor rendering types, macros, and helpers.
//!
//! Importing `aethereal_render::prelude::*` brings the renderer's mail kinds, resource IDs, pass types, safe GPU byte
//! packing, full-screen quad helper, and atomic [`BundleBuilder`] into scope without exposing host-only `wgpu` or
//! chassis internals.
//!
//! ```
//! use aethereal_render::prelude::*;
//!
//! pass!(
//!     struct Scene = "aether.doc.prelude_scene";
//!     struct Post = "aether.doc.prelude_post";
//! );
//!
//! let layout = VertexLayout::from_formats(&[VertexFormat::Float32x3, VertexFormat::Snorm16x2]);
//! assert_eq!(layout.stride, 16);
//! assert_eq!(FullscreenQuad::layout().stride, 8);
//!
//! let mut writer = GpuWriter::new();
//! writer.put(&[1.0_f32, 0.5, 0.25, 1.0]);
//! assert_eq!(writer.len(), 16);
//!
//! let _scene = PassName::of::<Scene>();
//! let _post = PassName::of::<Post>();
//! ```

pub use crate::bundle::{
    BundleBind, BundleBuilder, BundleDispatch, BundleDispatchTarget, BundleDoes, BundleDrawn, BundleFrame,
    BundleFrameRef, BundleHandles, BundleInvocations, BundleJoin, BundleOutput, BundlePassSpec, BundlePlace, BundleRef,
    BundleRefused, BundleResource, BundleStep, Bundled, CreateBundle, Slot, SlotKind,
};
pub use crate::compute::{ComputeId, Computed, CreateCompute};
pub use crate::dispatch::{
    CreateDispatch, Dispatch, DispatchId, DispatchRan, DispatchRefused, Dispatched, Invocations, Runs, Unrun,
};
pub use crate::draw_list::{Area, Callee, Clip, DrawList, Entry, Pointer};
pub use crate::effect::{CreateEffect, EffectId, Effected, MadeEffect, Read};
pub use crate::frame::{
    Attachment, CreateFrame, DepthUse, Does, Ends, Frame, FrameBuilder, FrameId, FrameRefused, Framed, Load,
    PassPicking, PassRefused, PassSpec, RunFrameOnce, Scale, SetFramePaused, ShapeOf, Shaped, Size, Target, TargetKind,
    TargetSize, TargetSpec,
};
pub use crate::instances::{CreateInstances, Instanced, InstancesId, InstancesRefused, WriteInstances};
pub use crate::mesh::{Attribute, CreateMesh, FullscreenQuad, MeshId, MeshRefused, Meshed, VertexFormat, VertexLayout};
pub use crate::pack::{GpuWriter, ToGpuBytes, f32_to_f16_bits, pack_gpu_bytes, pack_gpu_slice};
pub use crate::pass;
pub use crate::pass::{Compute, Interface, Main, Pass, PassName};
pub use crate::placement::{
    Bind, Compare, ComparisonSampling, Drawn, Filter, Join, JoinRefused, Place, Placed, PlacementId, PlacementRefused,
    Resource, Sampling, Wrap,
};
pub use crate::program::{
    Access, Binding, BindingKind, Blend, ColourWriteMask, Coverage, CreateProgram, Cull, Depth, DepthBias,
    DepthCompare, PerInstance, ProgramId, ProgramRefused, Programmed, Stage, StorageTexture3dFormat, TargetState,
    TargetStates,
};
pub use crate::readback::{
    Pixels, ReadBack, ReadFrameTarget, ReadRefused, ReadStorage, Readable, Region, StorageContents, StorageRange,
    TargetPixels,
};
pub use crate::shape::{ColourFormat, Colours, DepthFormat, MAX_COLOUR_TARGETS, Samples, Shape};
pub use crate::stats::{
    Alive, AtlasFill, DescribeGpu, FrameBudget, FrameDrawing, FrameDrawn, FrameStats, GpuDescribed, GpuMemory,
    GpuTimes, PassTime, SubscribeFrameStats, SubscribeGpuTimes, UnsubscribeFrameStats, UnsubscribeGpuTimes,
};
pub use crate::storage::{CreateStorage, CreateZeroedStorage, StorageId, StorageRefused, Stored, WriteStorage};
pub use crate::texture::{
    CreateTexture, CreateTexture3d, Texture3dId, Texture3dRefused, TextureFormat, TextureId, TextureRefused, Textured,
    Textured3d, WriteTexture3d,
};
pub use crate::uniforms::{CreateUniforms, Uniformed, UniformsId, UniformsRefused, WriteUniforms};
pub use crate::{Release, Renderer, Rendering};
