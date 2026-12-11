// The hen of the logo, in a few small scenes: while the phone is read, while files are copied,
// when they are safe, when the archive is empty, when no phone is found, and on an error.
// The scenes are SVG with SMIL animations, no library. When the computer asks for less motion,
// the hens stand still.
import { createContext, useContext, useEffect, useState, type ReactNode } from "react";

const LINE = "#b45f06";
const DARK = "#7a3f04";
const FEET = "#e8a33d";
const COMB = "#d2402a";
const CREAM = "#fcefdc";
const GRAIN = "#c9862a";
const GROUND = "#e9c48f";

/** False when the hens stand still. */
const Moving = createContext(true);

/** True when the computer asks for less motion (Windows: "Animation effects" off). */
function useStill(): boolean {
  const query = "(prefers-reduced-motion: reduce)";
  const [still, setStill] = useState(() => window.matchMedia?.(query).matches ?? false);
  useEffect(() => {
    const list = window.matchMedia?.(query);
    if (!list) return;
    const change = () => setStill(list.matches);
    list.addEventListener("change", change);
    return () => list.removeEventListener("change", change);
  }, []);
  return still;
}

interface AnimProps {
  dur: string;
  values: string;
  keyTimes?: string;
  begin?: string;
}

/** A transform that repeats, unless the hens stand still. */
function Turn(props: AnimProps & { type: "rotate" | "translate" | "scale" }) {
  if (!useContext(Moving)) return null;
  return (
    <animateTransform
      attributeName="transform"
      type={props.type}
      dur={props.dur}
      keyTimes={props.keyTimes}
      values={props.values}
      begin={props.begin}
      repeatCount="indefinite"
    />
  );
}

/** An attribute that changes and repeats, unless the hens stand still. */
function Change(props: AnimProps & { attr: string }) {
  if (!useContext(Moving)) return null;
  return (
    <animate
      attributeName={props.attr}
      dur={props.dur}
      keyTimes={props.keyTimes}
      values={props.values}
      begin={props.begin}
      repeatCount="indefinite"
    />
  );
}

/** The frame of a scene: decorative, the text next to it says the same. */
function Scene(props: { viewBox: string; className: string; moving?: boolean; children: ReactNode }) {
  const still = useStill();
  return (
    <Moving.Provider value={!still && props.moving !== false}>
      <svg className={`hen ${props.className}`} viewBox={props.viewBox} aria-hidden="true">
        {props.children}
      </svg>
    </Moving.Provider>
  );
}

// The parts of the hen, drawn facing left in a 26 by 26 box, feet at y 23.3.

function Legs() {
  return (
    <path
      d="M11.5 20.7L11.2 23.3M10 23.7L11.2 23.3L12.4 23.7M15.1 20.7L15.4 23.3M14.2 23.7L15.4 23.3L16.6 23.7"
      fill="none"
      stroke={FEET}
      strokeWidth="1"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  );
}

function Body() {
  return (
    <>
      <path
        d="M6.8 13.5C6.8 18 9.7 21 13.5 21C18 21 21 18 21 13.5L21.6 7.2L18 10.4C16.2 9.2 13.6 9.6 11.6 10.8C9.6 10.2 6.8 11 6.8 13.5z"
        fill="#fff"
        stroke={LINE}
        strokeWidth="1.3"
        strokeLinejoin="round"
      />
      <path d="M19.4 12.4L21 9.1" fill="none" stroke={LINE} strokeWidth="0.9" strokeLinecap="round" />
    </>
  );
}

function Wing() {
  return (
    <path d="M13.4 14.4C14.8 17.2 17.6 17.8 19.4 16.2" fill="none" stroke={LINE} strokeWidth="1.2" strokeLinecap="round" />
  );
}

/** Comb, head, neck, beak and wattle; the neck turns around (9.5, 12). */
function Head() {
  return (
    <>
      <path
        d="M7.2 4.6C6.7 3.3 7.6 2.4 8.5 3C8.7 1.8 10.3 1.6 10.5 2.9C11.4 2.5 12.3 3.5 11.4 4.7Z"
        fill={COMB}
      />
      <circle cx="9.1" cy="6.4" r="2.7" fill="#fff" stroke={LINE} strokeWidth="1.3" />
      <path d="M7 7.4L7.3 12.6L11.9 11.6L11.3 7.4Z" fill="#fff" />
      <path
        d="M6.6 7.4C6.8 9.2 7.3 10.6 7.1 12.3M11.7 7.3C11.6 8.7 11.9 10 12.4 11"
        fill="none"
        stroke={LINE}
        strokeWidth="1.3"
        strokeLinecap="round"
      />
      <path d="M6.5 6L4.5 6.9L6.5 7.7z" fill={FEET} />
      <path d="M6.6 8C6.1 8.8 6.3 9.7 7.1 9.7C7.5 9.1 7.3 8.4 6.9 8Z" fill={COMB} />
    </>
  );
}

/** An open eye, which blinks at the given times. */
function Eye(props: { blink?: AnimProps }) {
  return (
    <ellipse cx="8.5" cy="6.1" rx="0.65" ry="0.65" fill={LINE}>
      {props.blink && <Change attr="ry" {...props.blink} />}
    </ellipse>
  );
}

/** A closed eye: happy (up) or asleep (down). */
function ClosedEye(props: { happy?: boolean }) {
  return (
    <path
      d={props.happy ? "M7.8 6.3Q8.5 5.5 9.2 6.3" : "M7.8 6.1Q8.5 6.8 9.2 6.1"}
      fill="none"
      stroke={LINE}
      strokeWidth="0.55"
      strokeLinecap="round"
    />
  );
}

function Strap() {
  return <path d="M7.5 9.6L6.6 12.7M11.4 10.6L10.6 12.6" stroke={DARK} strokeWidth="0.7" strokeLinecap="round" />;
}

function Camera() {
  return (
    <g transform="rotate(-7 8.1 15.3)">
      <rect x="5.4" y="12.1" width="2.2" height="1.2" rx="0.3" fill={DARK} />
      <rect x="9.9" y="12.3" width="1.1" height="0.8" rx="0.2" fill={FEET} />
      <rect x="4.4" y="12.8" width="7.4" height="5" rx="1.1" fill={DARK} />
      <circle cx="8.1" cy="15.3" r="1.85" fill={CREAM} />
      <circle cx="8.1" cy="15.3" r="0.95" fill="#4a2602" />
      <circle cx="7.7" cy="14.9" r="0.3" fill={CREAM} />
    </g>
  );
}

// Three pecks in the first fifth of the loop: the body bends at the feet, the head at the neck,
// and the camera keeps hanging.
const PECKS = "0;0.02;0.05;0.08;0.11;0.14;0.17;0.2;1";
const peck = (angle: number, x: number, y: number) =>
  [0, 0, angle, 0, angle, 0, angle, 0, 0].map((a) => `${a} ${x} ${y}`).join(";");

/** While the phone or the folder is read: the hen pecks on the left, walks right, looks around, and comes back. */
export function HenReading() {
  const dur = "8s";
  // Grains go one at each peck, and come back while the hen looks around.
  const grain = (x: number, y: number, at: number) => (
    <ellipse cx={x} cy={y} rx="0.45" ry="0.32" fill={GRAIN}>
      <Change
        attr="opacity"
        dur={dur}
        keyTimes={`0;${at};${at + 0.01};${0.58 + at / 5};${0.6 + at / 5};1`}
        values="1;1;0;0;1;1"
      />
    </ellipse>
  );
  return (
    <Scene viewBox="0 0 40 27" className="reading-hen">
      <ellipse cx="20" cy="23.6" rx="17" ry="2.2" fill={GROUND} opacity="0.35" />
      {grain(4.2, 22, 0.05)}
      {grain(3, 22.7, 0.11)}
      {grain(5.4, 22.8, 0.17)}
      <g>
        <Turn type="translate" dur={dur} keyTimes="0;0.23;0.36;0.65;0.82;1" values="0 0;0 0;14 0;14 0;0 0;0 0" />
        <g transform="translate(4 9.8) scale(0.62)">
          <g>
            <Turn
              type="translate"
              dur={dur}
              keyTimes="0;0.23;0.255;0.28;0.305;0.33;0.36;0.65;0.675;0.7;0.725;0.75;0.775;0.8;0.82;1"
              values="0 0;0 0;0 -0.9;0 0;0 -0.9;0 0;0 0;0 0;0 -0.9;0 0;0 -0.9;0 0;0 -0.9;0 0;0 0;0 0"
            />
            <g transform="translate(13 0)">
              <g>
                <Turn
                  type="scale"
                  dur={dur}
                  keyTimes="0;0.2;0.23;0.44;0.47;0.54;0.57;0.62;0.65;1"
                  values="1 1;1 1;-1 1;-1 1;1 1;1 1;-1 1;-1 1;1 1;1 1"
                />
                <g transform="translate(-13 0)">
                  <g>
                    <Turn type="rotate" dur={dur} keyTimes={PECKS} values={peck(-25, 12.5, 23.3)} />
                    <Legs />
                    <Body />
                    <Wing />
                    <g>
                      <Turn type="rotate" dur={dur} keyTimes={PECKS} values={peck(-65, 9.5, 12)} />
                      <Head />
                      <Eye
                        blink={{
                          dur,
                          keyTimes: "0;0.49;0.5;0.51;0.59;0.6;0.61;1",
                          values: "0.65;0.65;0.08;0.65;0.65;0.08;0.65;0.65",
                        }}
                      />
                    </g>
                    <Strap />
                    <g>
                      <Turn type="rotate" dur={dur} keyTimes={PECKS} values={peck(22, 8.6, 12.4)} />
                      <Camera />
                    </g>
                  </g>
                </g>
              </g>
            </g>
          </g>
        </g>
      </g>
    </Scene>
  );
}

/** While files are copied: the hen carries a photo along the bar to the coop, as far as the copy has got. */
export function HenCopying(props: { share: number; paused: boolean }) {
  const share = Math.min(1, Math.max(0, props.share));
  return (
    <Scene viewBox="0 0 80 20" className="copy-hen" moving={!props.paused}>
      <rect x="2" y="18.6" width="64" height="0.9" rx="0.45" fill={GROUND} opacity="0.5" />
      <rect
        className="copy-hen-done"
        x="2"
        y="18.6"
        width={64 * share}
        height="0.9"
        rx="0.45"
        fill={props.paused ? "#d2a463" : LINE}
      />
      <path d="M65.6 9.8L70.5 5.4L75.4 9.8" fill="none" stroke={LINE} strokeWidth="0.8" strokeLinecap="round" strokeLinejoin="round" />
      <rect x="66.6" y="9.2" width="7.8" height="9.6" fill="#fff" stroke={LINE} strokeWidth="0.7" />
      <path d="M69 18.8V15.6a1.5 1.5 0 0 1 3 0V18.8z" fill={DARK} />
      <g className="copy-hen-walker" style={{ transform: `translateX(${50.5 * share}px)` }}>
        <g transform="translate(0 3.6) scale(0.62)">
          <g>
            <Turn type="translate" dur="0.5s" values="0 0;0 -0.9;0 0" />
            <g transform="translate(26 0) scale(-1 1)">
              <Legs />
              <Body />
              <Wing />
              <rect x="0.6" y="5.2" width="4.4" height="3.6" rx="0.3" fill="#fff" stroke={DARK} strokeWidth="0.4" />
              <rect x="1.1" y="5.7" width="3.4" height="2" fill="#8ec5e8" />
              <path d="M1.1 7.7L2.4 6.6L3.3 7.2L4.5 6.3V7.7z" fill="#6aa84f" />
              <Head />
              <Eye />
              <Strap />
              <Camera />
            </g>
          </g>
        </g>
      </g>
    </Scene>
  );
}

/** When the files are safe: the hen jumps for joy, twice, and flaps. */
export function HenHappy() {
  const dur = "3s";
  const keyTimes = "0;0.1;0.25;0.4;0.55;0.7;1";
  const star = (x: number, y: number, r: number, fill: string, values: string) => (
    <g transform={`translate(${x} ${y})`}>
      <path
        d={`M0 ${-r}L${r / 4} ${-r / 4}L${r} 0L${r / 4} ${r / 4}L0 ${r}L${-r / 4} ${r / 4}L${-r} 0L${-r / 4} ${-r / 4}Z`}
        fill={fill}
        opacity="0"
      >
        <Change attr="opacity" dur={dur} keyTimes={keyTimes} values={values} />
      </path>
    </g>
  );
  return (
    <Scene viewBox="0 0 40 27" className="happy-hen">
      <ellipse cx="20" cy="25.8" rx="9" ry="1.1" fill={GROUND} opacity="0.45">
        <Change attr="rx" dur={dur} keyTimes={keyTimes} values="9;9;6;9;6;9;9" />
      </ellipse>
      {star(5, 6.5, 1.2, FEET, "0;0;1;0;1;0;0")}
      {star(31, 4, 1.4, FEET, "0;0;0;1;0;1;0")}
      {star(34, 12, 1, COMB, "0;0;1;0;1;0;0")}
      <g transform="translate(7 2)">
        <g>
          <Turn type="translate" dur={dur} keyTimes={keyTimes} values="0 0;0 0;0 -3;0 0;0 -3;0 0;0 0" />
          <Legs />
          <Body />
          <g>
            <Turn
              type="rotate"
              dur={dur}
              keyTimes={keyTimes}
              values="0 13.4 14.4;0 13.4 14.4;-35 13.4 14.4;0 13.4 14.4;-35 13.4 14.4;0 13.4 14.4;0 13.4 14.4"
            />
            <Wing />
          </g>
          <Head />
          <ClosedEye happy />
          <Strap />
          <Camera />
        </g>
      </g>
    </Scene>
  );
}

/** When there is nothing yet: the hen dozes on an empty nest. */
export function HenNest() {
  const dur = "3s";
  const z = (begin: string, from: string, to: string, size: number) => (
    <g opacity="0">
      <Change attr="opacity" dur={dur} begin={begin} values="0;1;0" />
      <Turn type="translate" dur={dur} begin={begin} values={`${from};${to}`} />
      <path
        d={`M0 0h${size}l${-size} ${size * 1.15}h${size}`}
        fill="none"
        stroke={LINE}
        strokeWidth={size / 3}
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </g>
  );
  return (
    <Scene viewBox="0 0 40 27" className="nest-hen">
      <g transform="translate(7 3)">
        <g>
          <Turn type="translate" dur={dur} values="0 0;0 -0.4;0 0" />
          <Body />
          <Wing />
          <g transform="rotate(-8 9.5 12)">
            <g>
              <Turn type="rotate" dur={dur} values="0 9.5 12;-6 9.5 12;0 9.5 12" />
              <Head />
              <ClosedEye />
            </g>
          </g>
          <Strap />
          <Camera />
        </g>
      </g>
      <path d="M6 20.6H34C33 25 28 26.6 20 26.6S7 25 6 20.6z" fill={GROUND} stroke={LINE} strokeWidth="0.8" strokeLinejoin="round" />
      <path
        d="M9 22.4l2.6 1.4M14 22.6l2.6 1.4M19.5 22.6l2.6 1.4M25 22.5l2.6 1.4M29.6 22.2l1.8 1"
        stroke={LINE}
        strokeWidth="0.6"
        strokeLinecap="round"
      />
      {z("0s", "19 6", "22 2", 1.4)}
      {z("1.5s", "20 5", "24 0.5", 1.1)}
    </Scene>
  );
}

/** When no phone is found: the hen looks at a cable that goes nowhere, and wonders. */
export function HenPuzzled() {
  const dur = "4s";
  return (
    <Scene viewBox="0 0 40 27" className="puzzled-hen">
      <ellipse cx="22" cy="24.6" rx="15" ry="1.6" fill={GROUND} opacity="0.35" />
      <path d="M0.5 24.6C4 23 6 26 9.5 24.2S12 23.6 12.6 23.4" fill="none" stroke={LINE} strokeWidth="0.7" strokeLinecap="round" />
      <rect x="12.4" y="22.6" width="2.2" height="1.4" rx="0.3" fill={DARK} />
      <rect x="14.6" y="22.95" width="0.9" height="0.7" fill="#c9a87a" />
      <g transform="translate(12 0)">
        <Legs />
        <Body />
        <Wing />
        <g>
          <Turn
            type="rotate"
            dur={dur}
            keyTimes="0;0.15;0.35;0.55;0.75;1"
            values="0 9.5 12;-25 9.5 12;-13 9.5 12;-34 9.5 12;-25 9.5 12;0 9.5 12"
          />
          <Head />
          <Eye />
        </g>
        <Strap />
        <Camera />
      </g>
      <Question dur={dur} />
    </Scene>
  );
}

/** The question mark over the puzzled hen: it comes and goes, or stays when the hens stand still. */
function Question(props: { dur: string }) {
  const moving = useContext(Moving);
  return (
    <g transform="translate(20 0.6)" opacity={moving ? 0 : 1}>
      <Change attr="opacity" dur={props.dur} keyTimes="0;0.3;0.4;0.8;1" values="0;0;1;1;0" />
      <path d="M0 0.9C0 -0.4 2 -0.4 2 0.9C2 1.8 1 1.8 1 2.9" fill="none" stroke={LINE} strokeWidth="0.5" strokeLinecap="round" />
      <circle cx="1" cy="3.9" r="0.32" fill={LINE} />
    </g>
  );
}

/** On an error: the hen shakes, ruffled, and loses a feather. */
export function HenRuffled() {
  const dur = "4s";
  return (
    <Scene viewBox="0 0 40 27" className="ruffled-hen">
      <ellipse cx="20" cy="24.6" rx="11" ry="1.6" fill={GROUND} opacity="0.35" />
      <g transform="translate(7 0)">
        <g>
          <Turn
            type="translate"
            dur={dur}
            keyTimes="0;0.04;0.08;0.12;0.16;0.2;1"
            values="0 0;-0.6 0;0.6 0;-0.6 0;0.6 0;0 0;0 0"
          />
          <Legs />
          <Body />
          <Wing />
          <Head />
          <path
            d="M10.9 4.3l1.4 -1M11.7 5.5l1.6 -0.3M11.6 6.9l1.5 0.5M20.6 8.2l1.4 -0.6"
            fill="none"
            stroke={LINE}
            strokeWidth="0.6"
            strokeLinecap="round"
          />
          <ellipse cx="8.5" cy="6.2" rx="0.8" ry="0.8" fill="#fff" stroke={LINE} strokeWidth="0.35" />
          <circle cx="8.3" cy="6.3" r="0.35" fill={LINE} />
          <path d="M7.4 4.6L9.4 5.1" fill="none" stroke={LINE} strokeWidth="0.45" strokeLinecap="round" />
          <Strap />
          <Camera />
        </g>
      </g>
      <g opacity="0">
        <Change attr="opacity" dur={dur} keyTimes="0;0.19;0.2;0.85;1" values="0;0;1;1;0" />
        <Turn type="translate" dur={dur} keyTimes="0;0.2;0.5;0.75;1" values="27 12;27 12;30.5 6;33 9.5;35.5 4" />
        <g>
          <Turn type="rotate" dur={dur} keyTimes="0;0.2;0.5;0.75;1" values="0;0;-40;20;-30" />
          <path d="M0 0C1.2 -1.6 3.2 -1.6 4 -0.4C3 0.6 1.2 0.8 0 0Z" fill="#fff" stroke={LINE} strokeWidth="0.4" />
          <path d="M0 0L3.6 -0.6" stroke={LINE} strokeWidth="0.3" />
        </g>
      </g>
    </Scene>
  );
}
