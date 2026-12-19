// Ported from the Doop "Developer manual" canvas.
export function MachineArt({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 510 398" className={className} aria-hidden="true">
      <defs>
        <pattern id="mesh" width="40" height="20" patternUnits="userSpaceOnUse">
          <path
            d="M0 10 20 0 40 10 20 20Z"
            fill="none"
            stroke="var(--color-sage)"
            strokeOpacity=".24"
            strokeWidth=".6"
          />
        </pattern>
      </defs>
      <rect width="510" height="398" fill="url(#mesh)" />
      <path
        d="M80 118v151M255 201v156M419 123v151M244 44v150"
        stroke="var(--color-mint)"
        strokeDasharray="3 5"
      />
      <g
        transform="translate(0 144)"
        stroke="var(--color-mint)"
        strokeWidth="1"
        strokeLinejoin="round"
      >
        <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="var(--color-dusk)" />
        <path d="M255 189v24" />
        <path d="M80 105l164-79 175 84-164 79Z" fill="var(--color-pine)" />
        <path d="M143 100l106-51 108 53-106 52Z" fill="none" />
        <path d="M163 100l86-41 88 43-86 42Z" fill="var(--color-shadow)" />
        <path d="M92 116v12" />
        <path d="M96 117.92v12" />
        <path d="M100 119.84v12" />
        <path d="M104 121.76v12" />
        <path d="M108 123.68v12" />
        <path d="M112 125.6v12" />
        <path d="M116 127.52v12" />
        <path d="M120 129.44v12" />
        <path d="M124 131.36v12" />
        <path d="M128 133.28v12" />
        <path d="M132 135.2v12" />
        <path d="M136 137.12v12" />
        <path d="M140 139.04v12" />
        <path d="M144 140.96v12" />
        <path d="M148 142.88v12" />
        <path d="M152 144.8v12" />
        <path d="M156 146.72v12" />
        <path d="M160 148.64v12" />
        <path d="M164 150.56v12" />
        <path d="M168 152.48v12" />
        <path d="M172 154.4v12" />
        <path d="M176 156.32v12" />
        <path d="M180 158.24v12" />
        <path d="M184 160.16v12" />
        <path d="M188 162.07999999999998v12" />
        <path d="M192 164v12" />
        <circle cx="235" cy="192" r="4" fill="var(--color-phosphor)" />
      </g>
      <g
        transform="translate(0 79)"
        stroke="var(--color-mint)"
        strokeWidth="1"
        strokeLinejoin="round"
      >
        <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="var(--color-pine)" />
        <path d="M255 189v24" />
        <path d="M80 105l164-79 175 84-164 79Z" fill="var(--color-sage)" />
        <g fill="var(--color-shadow)">
          <path d="M163 105l86-42 88 43-86 42Z" />
          <path d="M112 105l106-51 13 6-106 51Z M271 151l106-51 13 6-106 51Z" />
        </g>
        <path d="M194 105l55-26 56 27-54 26Z" fill="var(--color-phosphor)" />
      </g>
      <g
        transform="translate(0 10)"
        stroke="var(--color-mint)"
        strokeWidth="1"
        strokeLinejoin="round"
      >
        <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="var(--color-teal)" />
        <path d="M255 189v24" />
        <path d="M80 105l164-79 175 84-164 79Z" fill="var(--color-phosphor)" />
        <path d="M80 105l164-79 175 84-164 79Z" stroke="var(--color-fog)" fill="none" />
        <g stroke="var(--color-pine)" strokeWidth="2">
          <path d="M135 111l87-42" />
          <path d="M142 114.4l87-42" />
          <path d="M149 117.8l87-42" />
          <path d="M156 121.2l87-42" />
          <path d="M163 124.6l87-42" />
          <path d="M170 128l87-42" />
          <path d="M177 131.4l87-42" />
          <path d="M184 134.8l87-42" />
          <path d="M191 138.2l87-42" />
          <path d="M198 141.6l87-42" />
          <path d="M205 145l87-42" />
          <path d="M212 148.4l87-42" />
        </g>
      </g>
      <g fill="var(--color-fog)" fontFamily="var(--font-mono)" fontSize="12">
        <path
          d="M335 97l48-55h95M124 197l-48-28H12M343 324l32 32h105"
          fill="none"
          stroke="var(--color-silver)"
        />
        <text x="385" y="34">
          Guest
        </text>
        <text x="12" y="161">
          Disk
        </text>
        <text x="379" y="347">
          Host
        </text>
      </g>
    </svg>
  );
}

export function LifecycleArt() {
  return (
    <svg
      className="block w-full font-mono"
      viewBox="0 0 1056 330"
      role="img"
      aria-label="Base image, running guest with temporary writes, then base image after exit"
    >
      <defs>
        <pattern id="dots" width="18" height="18" patternUnits="userSpaceOnUse">
          <circle cx="3" cy="3" r=".8" fill="var(--color-sage)" opacity=".28" />
        </pattern>
      </defs>
      <rect width="100%" height="100%" fill="url(#dots)" />
      <path d="M351 26v278M703 26v278" stroke="var(--color-edge)" />
      <g transform="translate(34 0)">
        <text x="0" y="34" fill="var(--color-mint)" fontSize="13">
          01 / PREPARE
        </text>
        <g transform="translate(0 56) scale(.57)">
          <g
            transform="translate(0 165)"
            stroke="var(--color-mint)"
            strokeWidth="1"
            strokeLinejoin="round"
          >
            <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="var(--color-dusk)" />
            <path d="M255 189v24" />
            <path d="M80 105l164-79 175 84-164 79Z" fill="var(--color-pine)" />
            <path d="M124 102l120-57 122 59-120 58Z" fill="none" />
            <circle cx="232" cy="190" r="4" />
          </g>
        </g>
        <text x="0" y="300" fontSize="14" fill="var(--color-fog)">
          Image → base disk
        </text>
      </g>
      <g transform="translate(386 0)">
        <text x="0" y="34" fill="var(--color-mint)" fontSize="13">
          02 / RUN
        </text>
        <g transform="translate(0 56) scale(.57)">
          <g
            transform="translate(0 165)"
            stroke="var(--color-mint)"
            strokeWidth="1"
            strokeLinejoin="round"
          >
            <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="var(--color-dusk)" />
            <path d="M255 189v24" />
            <path d="M80 105l164-79 175 84-164 79Z" fill="var(--color-pine)" />
            <path d="M124 102l120-57 122 59-120 58Z" fill="none" />
            <circle cx="232" cy="190" r="4" />
          </g>
          <g
            transform="translate(0 102)"
            stroke="var(--color-mint)"
            strokeWidth="1"
            strokeLinejoin="round"
          >
            <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="var(--color-pine)" />
            <path d="M255 189v24" />
            <path d="M80 105l164-79 175 84-164 79Z" fill="var(--color-sage)" />
            <path d="M164 105l86-42 88 43-86 42Z" fill="var(--color-shadow)" />
          </g>
          <g
            transform="translate(0 22)"
            stroke="var(--color-mint)"
            strokeWidth="1"
            strokeLinejoin="round"
          >
            <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="var(--color-teal)" />
            <path d="M255 189v24" />
            <path d="M80 105l164-79 175 84-164 79Z" fill="var(--color-phosphor)" />
            <path d="M135 111l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M142 114.4l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M149 117.8l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M156 121.2l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M163 124.6l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M170 128l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M177 131.4l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M184 134.8l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M191 138.2l87-42" stroke="var(--color-pine)" strokeWidth="3" />
            <path d="M198 141.6l87-42" stroke="var(--color-pine)" strokeWidth="3" />
          </g>
        </g>
        <text x="0" y="300" fontSize="14" fill="var(--color-fog)">
          Writes go to an overlay
        </text>
      </g>
      <g transform="translate(738 0)">
        <text x="0" y="34" fill="var(--color-mint)" fontSize="13">
          03 / EXIT
        </text>
        <g transform="translate(0 56) scale(.57)">
          <g
            transform="translate(0 165)"
            stroke="var(--color-mint)"
            strokeWidth="1"
            strokeLinejoin="round"
          >
            <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="var(--color-dusk)" />
            <path d="M255 189v24" />
            <path d="M80 105l164-79 175 84-164 79Z" fill="var(--color-pine)" />
            <path d="M124 102l120-57 122 59-120 58Z" fill="none" />
            <circle cx="232" cy="190" r="4" />
          </g>
          <g opacity=".34" strokeDasharray="7 8">
            <g
              transform="translate(0 102)"
              stroke="var(--color-mint)"
              strokeWidth="1"
              strokeLinejoin="round"
            >
              <path d="M80 105l175 84 164-79v24l-164 79-175-84Z" fill="none" />
              <path d="M255 189v24" />
              <path d="M80 105l164-79 175 84-164 79Z" fill="none" />
              <path d="M164 105l86-42 88 43-86 42Z" fill="var(--color-shadow)" />
            </g>
          </g>
        </g>
        <text x="0" y="300" fontSize="14" fill="var(--color-fog)">
          The base stays unchanged
        </text>
      </g>
    </svg>
  );
}
