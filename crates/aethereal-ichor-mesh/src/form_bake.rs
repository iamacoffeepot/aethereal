use crate::grain::Grains;
use crate::ribbon::Sweep;
use crate::solid::Extraction;
use crate::work::Work;
use crate::{BakeRefused, Detail, Layer, MeshPart, Progress};
use aethereal_ichor_sdf::{ExpressionId, Form, FormField, Section, Solid, Surface};
use core::mem;

/// A form on its way to being meshes: each of its solids and what its expressions move of it, then its ribbons.
///
/// It is made with [`FormBake::new`], and moved on by [`FormBake::advance`] until that says it is done. The same form
/// and detail make the same bytes on every host, however the work is cut into slabs.
///
/// A refusal is final: it is given again to every later call, and [`FormBake::finish`] then gives nothing.
#[derive(Debug)]
pub struct FormBake {
    form: Form,
    detail: Detail,
    grains: Grains,
    /// One for each [`Layer`], in their order.
    parts: [MeshPart; 3],
    stage: Stage,
}

#[derive(Debug)]
enum Stage {
    /// Extracting the solid at `solid` of the form's, with what its expressions move of it.
    Solid {
        solid: usize,
        extraction: Box<Extraction<FormField>>,
    },
    /// Sweeping the ribbon at `ribbon`.
    Ribbon {
        ribbon: usize,
        sweep: Box<Sweep>,
    },
    Made,
    Refused(BakeRefused),
}

impl FormBake {
    /// `form` cut as finely as `detail` says, or what is wrong with either.
    pub fn new(form: Form, detail: Detail) -> Result<Self, BakeRefused> {
        form.check()?;
        detail.finest_meters()?;
        let grains = Grains::of(&form.skeleton);
        let parts = [Layer::Solid, Layer::Sheet, Layer::Veil].map(MeshPart::new);
        let mut bake = Self { form, detail, grains, parts, stage: Stage::Made };
        bake.stage = bake.solid(0)?;
        Ok(bake)
    }

    /// Goes on for about `cells` more cells, and says whether that was the last of it.
    ///
    /// A cell looked at counts one, as does each crossing and vertex worked out, and each asks the field for its
    /// distance some ten times at the most.
    pub fn advance(&mut self, cells: u32) -> Result<Progress, BakeRefused> {
        let mut work = Work::slab(cells);
        while !work.is_spent() {
            let next = match mem::replace(&mut self.stage, Stage::Made) {
                Stage::Solid { solid, extraction } => self.extract(solid, extraction, &mut work),
                Stage::Ribbon { ribbon, sweep } => self.sweep(ribbon, sweep, &mut work),
                Stage::Made => return Ok(Progress::Done),
                Stage::Refused(refused) => Err(refused),
            };
            match next {
                Ok(stage) => self.stage = stage,
                Err(refused) => {
                    self.stage = Stage::Refused(refused);
                    return Err(refused);
                }
            }
        }

        match self.stage {
            Stage::Made => Ok(Progress::Done),
            _ => Ok(Progress::More),
        }
    }

    /// The layers that have triangles, leaving none. There are none before [`FormBake::advance`] has said it is done.
    pub fn finish(&mut self) -> Vec<MeshPart> {
        if !matches!(self.stage, Stage::Made) {
            return Vec::new();
        }
        let parts = mem::replace(&mut self.parts, [Layer::Solid, Layer::Sheet, Layer::Veil].map(MeshPart::new));
        parts.into_iter().filter(|part| !part.indices.is_empty()).collect()
    }

    /// The stage that extracts the solid at `solid`, or the first ribbon when there are no more.
    fn solid(&self, solid: usize) -> Result<Stage, BakeRefused> {
        let Some(&Solid { node, spared }) = self.form.solids.get(solid) else {
            return self.ribbon(0);
        };
        let field = FormField::new(&self.form, node)?;
        let extraction = Extraction::grained(field, self.detail.sparing(spared), self.grains.clone())?;
        Ok(Stage::Solid { solid, extraction: Box::new(extraction) })
    }

    fn extract(
        &mut self,
        solid: usize,
        mut extraction: Box<Extraction<FormField>>,
        work: &mut Work,
    ) -> Result<Stage, BakeRefused> {
        if extraction.work(&|number| expressed(&self.form, solid, number), work)? == Progress::More {
            return Ok(Stage::Solid { solid, extraction });
        }
        self.parts[0].add(extraction.mesh());
        self.parts[0].check_size()?;
        self.solid(solid + 1)
    }

    /// The stage that sweeps the ribbon at `ribbon`, or the end when there are no more.
    fn ribbon(&self, ribbon: usize) -> Result<Stage, BakeRefused> {
        let Some(content) = self.form.ribbons.get(ribbon) else {
            return Ok(Stage::Made);
        };
        Ok(Stage::Ribbon { ribbon, sweep: Box::new(Sweep::new(content, self.detail)?) })
    }

    fn sweep(&mut self, ribbon: usize, mut sweep: Box<Sweep>, work: &mut Work) -> Result<Stage, BakeRefused> {
        let content = &self.form.ribbons[ribbon];
        if sweep.advance(content, work)? == Progress::More {
            return Ok(Stage::Ribbon { ribbon, sweep });
        }
        let layer = match (content.surface, &content.section) {
            (Surface::Veil, _) => 2,
            (Surface::Opaque, Section::Sheet { .. }) => 1,
            (Surface::Opaque, Section::Lock { .. }) => 0,
        };
        self.parts[layer].add(sweep.mesh());
        self.parts[layer].check_size()?;
        self.ribbon(ribbon + 1)
    }
}

/// The field of the solid at `solid` as the expression numbered `number` has it, or `None` past the last.
fn expressed(form: &Form, solid: usize, number: usize) -> Result<Option<(ExpressionId, FormField)>, BakeRefused> {
    let Ok(expression) = u16::try_from(number).map(ExpressionId) else {
        return Ok(None);
    };
    if number >= form.expressions.len() {
        return Ok(None);
    }
    let field = FormField::expressing(form, form.solids[solid].node, expression)?;
    Ok(Some((expression, field)))
}
