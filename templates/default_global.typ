// TyPress default global Typst template (dual-target: HTML + Paged PDF)

// 1. Remote image macro:
//    - HTML target: emits native <img> tag directly (zero bandwidth, no Base64)
//    - Paged (PDF) target: embeds cached remote image from /_remote/manifest.json
//      or degrades gracefully to a styled placeholder box
#let pic(url, alt: "", caption: none, width: auto) = context {
  if target() == "html" {
    html.elem("figure", attrs: (class: "typ-figure"), {
      html.elem("img", attrs: (
        src: url,
        alt: alt,
        loading: "lazy",
        decoding: "async",
      ))
      if caption != none {
        html.elem("figcaption", caption)
      }
    })
  } else {
    let manifest = json("/_remote/manifest.json")
    if url in manifest {
      let local_path = manifest.at(url)
      let img_el = if width == auto {
        image(local_path, width: 100%)
      } else {
        image(local_path, width: width)
      }
      if caption != none {
        figure(img_el, caption: caption)
      } else {
        align(center, img_el)
      }
    } else {
      block(
        width: 100%,
        inset: 10pt,
        radius: 4pt,
        stroke: 0.6pt + luma(180),
        fill: luma(248),
      )[
        #text(size: 8.5pt, fill: luma(90))[
          *Image:* #(if alt != "" { alt } else { url }) \
          #text(size: 7.5pt, fill: luma(130))[#url]
        ]
      ]
    }
  }
}

// 2. Callout macro: kind supports "note" | "tip" | "warning" | "important"
#let callout(kind: "note", title: none, body) = context {
  let label = if title != none {
    title
  } else if kind == "tip" {
    "Tip"
  } else if kind == "warning" {
    "Warning"
  } else if kind == "important" {
    "Important"
  } else {
    "Note"
  }
  if target() == "html" {
    html.elem("aside", attrs: (class: "typ-callout typ-callout-" + kind), {
      html.elem("div", attrs: (class: "typ-callout-title"), label)
      html.elem("div", attrs: (class: "typ-callout-body"), body)
    })
  } else {
    let accent = if kind == "tip" {
      rgb("#0f766e")
    } else if kind == "warning" {
      rgb("#b45309")
    } else if kind == "important" {
      rgb("#b91c1c")
    } else {
      rgb("#2563eb")
    }
    let bg = if kind == "tip" {
      rgb("#f0fdfa")
    } else if kind == "warning" {
      rgb("#fffbeb")
    } else if kind == "important" {
      rgb("#fef2f2")
    } else {
      rgb("#eff6ff")
    }
    block(
      width: 100%,
      inset: (x: 12pt, y: 10pt),
      radius: (right: 4pt),
      fill: bg,
      stroke: (left: 3pt + accent),
      breakable: true,
    )[
      #text(weight: "bold", fill: accent)[#label]
      #v(4pt)
      #body
    ]
  }
}

// 3. Vector graphics frame wrapper:
//    - HTML target: renders as inline SVG via html.frame
//    - Paged target: native vector graphics
#let frame(body) = context {
  if target() == "html" {
    html.elem("div", attrs: (class: "typ-frame"), html.frame({
      set text(
        font: (
          "Libertinus Serif",
          "Noto Serif CJK SC",
          "Source Han Serif SC",
          "Microsoft YaHei",
          "SimSun",
        ),
        lang: "zh",
      )
      body
    }))
  } else {
    body
  }
}

// 4. Document wrapper invoked automatically by TyPress via MAIN_HEADER:
//    - HTML target: sets language metadata only (zero page/font warnings;
//      page chrome and article header are rendered by the web theme)
//    - Paged (PDF) target: applies A4 layout, CJK fallback fonts, styled code/links,
//      and a publication-grade title header when `meta.title` is non-empty
#let typress_doc(meta, body) = {
  set text(lang: "zh")
  show: doc => context if target() == "paged" {
    set text(
      font: (
        "Libertinus Serif",
        "Noto Serif CJK SC",
        "Source Han Serif SC",
        "Microsoft YaHei",
        "SimSun",
      ),
      size: 10.5pt,
    )
    set page(paper: "a4", margin: (x: 2.2cm, y: 2.4cm), numbering: "1 / 1")
    set par(leading: 0.72em, justify: true)
    show raw.where(block: true): block.with(
      fill: luma(246),
      inset: 10pt,
      radius: 4pt,
      width: 100%,
      stroke: 0.5pt + luma(222),
    )
    show link: set text(fill: rgb("#1d4ed8"))

    let doc_title = meta.at("title", default: "")
    if doc_title != "" {
      let doc_summary = meta.at("summary", default: "")
      let doc_author = meta.at("author", default: "")
      let doc_published = meta.at("published_at", default: "")
      let doc_tags = meta.at("tags", default: ())

      let meta_parts = ()
      if doc_author != "" {
        meta_parts.push(doc_author)
      }
      if doc_published != "" {
        let date_str = if doc_published.match(regex("^[0-9]{4}-[0-9]{2}-[0-9]{2}T")) != none {
          doc_published.slice(0, 10)
        } else {
          doc_published
        }
        meta_parts.push(date_str)
      }
      if type(doc_tags) == array and doc_tags.len() > 0 {
        let non_empty_tags = doc_tags.filter(t => type(t) == str and t != "")
        if non_empty_tags.len() > 0 {
          meta_parts.push(non_empty_tags.map(t => "#" + t).join(", "))
        }
      }

      block(width: 100%, above: 0pt, below: 0pt, {
        set par(leading: 0.55em, justify: false)
        block(above: 0pt, below: 0pt, text(size: 19pt, weight: "bold", fill: luma(20), doc_title))
        if doc_summary != "" {
          block(above: 4pt, below: 0pt, text(size: 9.5pt, fill: luma(90), doc_summary))
        }
        if meta_parts.len() > 0 {
          block(above: 6pt, below: 0pt, text(size: 8.5pt, fill: luma(110), meta_parts.join(" · ")))
        }
        block(above: 8pt, below: 0pt, line(length: 100%, stroke: 0.5pt + luma(215)))
      })
      v(10pt)
    }

    doc
  } else {
    doc
  }
  body
}
