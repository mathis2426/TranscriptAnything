// « Carte des notions »: the central idea, the notions of the chapters
// (★ essential) and their secondary notions, drawn as SVG from the course
// data (`layoutMap`: same data, same drawing). Colours come from the theme
// tokens, so the map follows the dark mode.

import { useMemo } from "react";
import { layoutMap } from "@/lib/courseView";
import type { ConceptMap as Map } from "@/types/projects";

export function ConceptMap({ map, label }: { map: Map; label: string }) {
  const layout = useMemo(() => layoutMap(map), [map]);
  const description = [map.center, ...map.notions.map((n) => `${n.label}${n.children.length ? ` (${n.children.join(", ")})` : ""}`)].join(" ; ");
  return (
    <svg
      viewBox={`0 0 ${layout.width} ${layout.height}`}
      width="100%"
      role="img"
      aria-label={`${label} : ${description}`}
      className="h-auto font-sans"
    >
      <g className="stroke-input" strokeWidth={2}>
        {layout.lines.map(([x1, y1, x2, y2], i) => (
          <line key={i} x1={x1} y1={y1} x2={x2} y2={y2} />
        ))}
      </g>
      <g textAnchor="middle">
        <rect
          x={layout.center.x - layout.center.w / 2}
          y={layout.center.y - layout.center.h / 2}
          width={layout.center.w}
          height={layout.center.h}
          rx={layout.center.h / 2}
          className="fill-primary"
        />
        <text
          x={layout.center.x}
          y={layout.center.y + layout.center.size * 0.36}
          fontSize={layout.center.size}
          fontWeight={800}
          className="fill-primary-foreground"
        >
          {layout.center.label}
        </text>
        {layout.notions.map((n, i) => (
          <g key={i}>
            <rect
              x={n.x - n.w / 2}
              y={n.y - n.h / 2}
              width={n.w}
              height={n.h}
              rx={n.h / 2}
              strokeWidth={n.essential ? 2 : 0}
              className={n.essential ? "fill-amber-soft stroke-amber" : "fill-primary-soft"}
            />
            <text
              x={n.x}
              y={n.y + n.size * 0.36}
              fontSize={n.size}
              fontWeight={n.essential ? 800 : 700}
              className={n.essential ? "fill-foreground" : "fill-primary"}
            >
              {n.label}
            </text>
          </g>
        ))}
      </g>
      <g fontSize={12} className="fill-muted-foreground">
        {layout.leaves.map((l, i) => (
          <text key={i} x={l.x} y={l.y} textAnchor={l.anchor}>
            {l.label}
          </text>
        ))}
      </g>
    </svg>
  );
}
