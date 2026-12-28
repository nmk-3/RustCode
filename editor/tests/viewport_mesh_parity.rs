use eframe::egui;
use egui::{Color32, FontId, pos2, Rect};
use egui::epaint::{Galley, Mesh, Tessellator, TessellationOptions, TextShape};
use egui::epaint::text::{Fonts, FontDefinitions, TextOptions, LayoutJob, TextFormat, cursor::CCursor};
use std::sync::Arc;
fn visible_mesh(g: Arc<Galley>, ppp: f32, rect: Rect) -> Mesh {
    let mut tess=Tessellator::new(ppp,TessellationOptions::default(),[2048,2048],vec![]);
    tess.set_clip_rect(rect);
    let mut m=Mesh::default();
    tess.tessellate_text(&TextShape::new(pos2(0.,0.),g,Color32::WHITE),&mut m);
    m
}
#[test]
fn compact_editor_mesh_matches_full_layout() {
    let mut txt="\nalpha β e\u{301} 🦀 字形 -> ·       \n        \nwide wide wide 0123456789 abcdefghijklmnopqrstuvwxyz\n".repeat(120);
    for i in 0..137 { txt.push_str(&format!("unique_{i} \u{3a9} e\u{301} \u{1f980} \u{7d42} {i:04}\n")); }
    let ft=FontDefinitions::default();let mut fs=Fonts::new(TextOptions::default(),ft);
    let mut n=0;
    for ppp in [1.,1.25,2.] {
        for wrap in [f32::INFINITY,83.] {
            let mut job=LayoutJob::default();job.wrap.max_width=wrap;
            job.append(&txt,0.0,TextFormat { font_id:FontId::monospace(15.),color:Color32::WHITE,..Default::default() });
            let ordinary=fs.with_pixels_per_point(ppp).layout_job(job.clone());
            let raw=fs.with_pixels_per_point(ppp).layout_editor_metrics(job.clone());
            assert!(!Arc::ptr_eq(&ordinary,&raw));
            assert_eq!(ordinary.rect,raw.rect);
            assert_eq!(ordinary.mesh_bounds,raw.mesh_bounds);
            assert_eq!(raw.num_indices,0);assert!(ordinary.num_indices>1000);
            assert_eq!(raw.rows.len(),ordinary.rows.len());assert_eq!(ordinary.end(),raw.end());
            let retained: usize=raw.rows.iter().map(|r|r.glyphs.len()).sum();
            if wrap.is_infinite() {
                assert_eq!(retained,0,"unwrapped offscreen shape arrays still retained");
            } else {
                assert!(retained>0,"wrapped rows should retain exact original glyph layout");
            }
            for (a,b) in raw.rows.iter().zip(&ordinary.rows) {
                assert_eq!(a.text(),b.text()); assert_eq!(a.size,b.size);
                assert_eq!(a.rect_without_leading_space(),b.rect_without_leading_space());
                let cs:Vec<_>=a.cell_metrics().map(|(ch,x,w,_)|(ch,x,w)).collect();
                let cs0:Vec<_>=b.cell_metrics().map(|(ch,x,w,_)|(ch,x,w)).collect();
                assert_eq!(cs,cs0);
                for (_,x,adv) in cs { let mid=0.5*(x+(x+adv));
                    for xf in [mid-0.005,mid,mid+0.005] { assert_eq!(a.char_at(xf),b.char_at(xf)); }
                }
            }

            for idx in (0..=txt.chars().count()).step_by(17) {
                let c=CCursor::new(idx); let p=raw.pos_from_cursor(c);
                assert_eq!(p,ordinary.pos_from_cursor(c));
                assert_eq!(raw.cursor_from_pos(p.center().to_vec2()),ordinary.cursor_from_pos(p.center().to_vec2()));
            }
            // Capture 3 independent frame-local copies (also covers concurrent panes).
            for y in [0.,raw.size().y/2.,raw.size().y-68.] {
                let clip=Rect::from_min_max(pos2(-3.,y),pos2(390.,y+68.));
                let mut view=raw.clone();
                Galley::prepare_editor_meshes(&mut view,&mut fs.with_pixels_per_point(ppp),y-2./ppp,y+68.+2./ppp);
                assert!(view.num_indices>0 && view.num_indices<ordinary.num_indices);
                let expected=visible_mesh(ordinary.clone(),ppp,clip);
                assert_eq!(visible_mesh(view.clone(),ppp,clip),expected);
                let n0=view.num_indices;
                Galley::prepare_editor_meshes(&mut view,&mut fs.with_pixels_per_point(ppp),-2.,68.);
                Galley::prepare_editor_meshes(&mut view,&mut fs.with_pixels_per_point(ppp),y-2./ppp,y+68.+2./ppp);
                assert_eq!(view.num_indices,n0);assert_eq!(visible_mesh(view,ppp,clip),expected);
                assert_eq!(raw.num_indices,0);
                n+=1;
            }
            // Decorated jobs must use the ordinary cache rather than a fake simple mesh.
            for style in [1,2] {
                let mut rich=job.clone();
                if style==1 { rich.sections[0].format.italics=true; } else { rich.sections[0].format.underline=egui::Stroke::new(1.,Color32::RED); }
                let a=fs.with_pixels_per_point(ppp).layout_job(rich.clone());
                let b=fs.with_pixels_per_point(ppp).layout_editor_metrics(rich);
                assert!(Arc::ptr_eq(&a,&b));n+=1;
            }
        }
    }
    assert_eq!(n,30);
}


fn simple_job(text: &str) -> LayoutJob {
    LayoutJob::simple(text.to_owned(), FontId::monospace(15.), Color32::WHITE, f32::INFINITY)
}

#[test]
fn deferred_children_keep_separate_keys_and_follow_parent_generations() {
    use egui::epaint::text::ViewportKey;
    let opt = TextOptions::default();
    let mut fs = Fonts::new(opt, FontDefinitions::default());
    let doc = "\nalpha\nalpha\nbeta\n\n";
    let (key, first) = fs.with_pixels_per_point(1.).layout_editor_keyed(simple_job(doc), true);
    assert_eq!(first.text(), doc);
    assert_eq!(first.rows.iter().map(|r| r.text()).collect::<Vec<_>>(), ["", "alpha", "alpha", "beta", "", ""]);
    assert_eq!(first.rows.iter().map(|r| r.ends_with_newline).collect::<Vec<_>>(), [true,true,true,true,true,false]);
    assert!(Arc::ptr_eq(&first.rows[1].row, &first.rows[2].row));
    let initial_entries = fs.num_galleys_in_cache();
    assert!(initial_entries >= 5);
    let (single_key, single) = fs.with_pixels_per_point(1.).layout_editor_keyed(simple_job("alpha"), true);
    assert_ne!(single_key, key);
    assert_eq!(single.text(), "alpha");
    assert_eq!(single.job.sections.len(), 1);
    assert_eq!(single.rows.len(), 1);
    assert!(!single.rows[0].ends_with_newline);
    // A public complete job for the same child key was not previously cached.
    assert_eq!(fs.num_galleys_in_cache(), initial_entries + 1);
    let full = fs.with_pixels_per_point(1.).layout_job(simple_job("alpha"));
    assert!(full.num_vertices > 0);
    assert_eq!(single.num_vertices, 0);
    for _ in 0..2 {
        fs.begin_pass(opt, ViewportKey::default());
        let reused = fs.with_pixels_per_point(1.).reuse_editor_key(key, &first).unwrap();
        assert!(Arc::ptr_eq(&reused, &first));
    }
    // Other public and ordinary galleys can disappear, but not the private
    // paragraph records reached through an active parent's generation.
    assert_eq!(fs.num_galleys_in_cache(), initial_entries);
    let (_, edited) = fs.with_pixels_per_point(1.).layout_editor_keyed(simple_job("\nalpha\ngamma\nbeta\n\n"), true);
    assert_eq!(edited.rows[2].text(), "gamma");
    assert!(Arc::ptr_eq(&first.rows[1].row, &edited.rows[1].row));
    assert!(Arc::ptr_eq(&first.rows[3].row, &edited.rows[3].row));
    assert!(!Arc::ptr_eq(&first.rows[2].row, &edited.rows[2].row));
    assert!(fs.with_pixels_per_point(1.25).reuse_editor_key(key, &first).is_none());
    let (_, dpi) = fs.with_pixels_per_point(1.25).layout_editor_keyed(simple_job(doc), true);
    assert_eq!(dpi.pixels_per_point, 1.25);
    assert!(!Arc::ptr_eq(&first.rows[1].row, &dpi.rows[1].row));
    // Drop cache entries even if frame-local or test code still holds Arcs.
    fs.begin_pass(opt, ViewportKey::default());
    fs.begin_pass(opt, ViewportKey::default());
    assert_eq!(fs.num_galleys_in_cache(), 0);
    assert!(fs.with_pixels_per_point(1.).reuse_editor_key(key, &first).is_none());
    assert_eq!(first.text(), doc);
    let (again_key, again) = fs.with_pixels_per_point(1.).layout_editor_keyed(simple_job(doc), true);
    assert!(fs.with_pixels_per_point(1.).reuse_editor_key(again_key, &again).is_some());
    // A change in options invalidates the font atlas-dependent glyph caches.
    // Old live Arcs cannot be reused or mark their old children as active.
    let new_options = TextOptions { font_hinting: !opt.font_hinting, ..opt };
    fs.begin_pass(new_options, ViewportKey::default());
    assert_eq!(fs.num_galleys_in_cache(), 0);
    assert!(fs.with_pixels_per_point(1.).reuse_editor_key(again_key, &again).is_none());
    let (_, rebuilt) = fs.with_pixels_per_point(1.).layout_editor_keyed(simple_job(doc), true);
    assert!(!Arc::ptr_eq(&again, &rebuilt));
    assert_eq!(rebuilt.text(), doc);
}

#[test]
fn compact_coordinates_preserve_f32_bits_and_wide_rows() {
    let options = TextOptions::default();
    let mut fs = Fonts::new(options, FontDefinitions::default());
    // Includes ASCII uniform advances, shaped combining sequences, CJK,
    // mixed-script/emoji fallback, whitespace, and x positions beyond u16
    // pixels (depending on font/DPI). Ordinary layout is the oracle.
    let text = format!("{}\n{}\n{}\n{}\n\n",
        "abcde0123456789 ".repeat(8),
        "e\u{301}字形🦀\t--  αβγ ".repeat(8),
        "z".repeat(10_500),
        "    \t Ω \u{200d} 🧪 ");
    for ppp in [1., 1.125, 1.25, 2., 2_f32.sqrt()] {
        let job = simple_job(&text);
        let raw = fs.with_pixels_per_point(ppp).layout_editor_metrics(job.clone());
        let ordinary = fs.with_pixels_per_point(ppp).layout_job(job);
        assert_eq!(raw.rect, ordinary.rect);
        assert_eq!(raw.end(), ordinary.end());
        // Some deliberately unusual strings (e.g. tab/ZWJ and their shape
        // boundaries) can take the pre-existing expanded glyph fallback.
        // Require the ordinary ASCII control row to exercise compact storage,
        // then validate every compact AND fallback row against the same oracle.
        assert!(raw.rows.first().is_some_and(|r| r.glyphs.is_empty()));
        assert_eq!(raw.rows.len(), ordinary.rows.len());
        eprintln!("scale {ppp}, expanded row lengths: {:?}",
            raw.rows.iter().enumerate().filter_map(|(i,r)| (!r.glyphs.is_empty()).then_some((i,r.glyphs.len()))).collect::<Vec<_>>());
        for (r, b) in raw.rows.iter().zip(&ordinary.rows) {
            assert_eq!(r.char_count_excluding_newline(), b.char_count_excluding_newline());
            assert_eq!(r.text(), b.text());
            let bits = |m: (char, f32, f32, u32)| (m.0, m.1.to_bits(), m.2.to_bits());
            // These are exactly the scalar metrics consumed by AccessKit and minimap.
            assert!(r.cell_metrics().map(bits).eq(b.cell_metrics().map(bits)));
            for (i, (_, x, adv, _)) in b.cell_metrics().enumerate().step_by(97) {
                use egui::epaint::text::CharIndex;
                assert_eq!(r.x_offset(CharIndex(i)).to_bits(), b.x_offset(CharIndex(i)).to_bits());
                let middle = 0.5 * (x + (x + adv));
                for q in [middle - 0.0001, middle, middle + 0.0001] {
                    assert_eq!(r.char_at(q), b.char_at(q));
                }
            }
        }
        for idx in [0, 1, 8, text.chars().count() / 2, text.chars().count() - 1, text.chars().count()] {
            assert_eq!(raw.pos_from_cursor(CCursor::new(idx)), ordinary.pos_from_cursor(CCursor::new(idx)));
        }
    }
}
