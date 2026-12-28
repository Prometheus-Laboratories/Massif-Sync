package massif.mod;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.mojang.authlib.properties.Property;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Base64;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import net.minecraft.core.Direction;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.util.Mth;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.entity.player.PlayerModelPart;

/**
 * The server's players, for the Massifs joined straight to it ({@link Remote}): no game draws them there, so each tick
 * says where they stand, how they turn and what they do, and Massif poses their model itself ({@code game_players}).
 * What a server does not keep, how their legs swing and their body turns, is worked out here from how they move, as the
 * game does. Their skins are Mojang's, downloaded once for each player and sent over as files of the link's folder.
 */
final class ServerPlayers {
	private static final Pattern TEXTURE = Pattern.compile("https?://textures\\.minecraft\\.net/texture/([0-9a-f]{1,80})");
	private static final HttpClient HTTP = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(10)).build();
	private static final Map<UUID, Seen> seen = new HashMap<>();

	private ServerPlayers() {}

	/** A skin, {@link #png} once it is here. */
	static final class Skin {
		/** What the profile says of it. */
		final String textures;
		String name = "";
		boolean slim;
		volatile byte[] png;

		// shortcut: a skin that does not come is not asked for again until its player joins again; they show in grey.
		Skin(String textures) {
			this.textures = textures;
			if (textures.isEmpty()) return;
			try {
				JsonObject skin = JsonParser.parseString(new String(Base64.getDecoder().decode(textures), StandardCharsets.UTF_8)).getAsJsonObject().getAsJsonObject("textures").getAsJsonObject("SKIN");
				Matcher url = TEXTURE.matcher(skin.get("url").getAsString());
				if (!url.matches()) return;
				name = url.group(1);
				slim = skin.has("metadata") && skin.getAsJsonObject("metadata").has("model") && skin.getAsJsonObject("metadata").get("model").getAsString().equals("slim");
				HttpRequest ask = HttpRequest.newBuilder(URI.create("https://textures.minecraft.net/texture/" + name)).timeout(Duration.ofSeconds(20)).build();
				HTTP.sendAsync(ask, HttpResponse.BodyHandlers.limiting(HttpResponse.BodyHandlers.ofByteArray(), 1 << 20)).whenComplete((r, error) -> {
					if (error == null && r.statusCode() == 200) png = r.body();
					else MassifServer.LOG.warn("Massif: a player's skin did not come: {}", error != null ? error.toString() : "status " + r.statusCode());
				});
			} catch (RuntimeException e) {
				// A profile without a skin, or not as Mojang writes it: none.
				MassifServer.LOG.debug("Massif: no skin in a player's profile", e);
			}
		}
	}

	/** A player as they move from tick to tick. */
	private static final class Seen {
		double x, z;
		float body, position, speed;
		Skin skin;
	}

	/** Each tick: the players of each Massif's dimension, to it. */
	static void show(List<Remote> massifs, List<ServerPlayer> players) {
		if (massifs.isEmpty()) {
			seen.clear();
			return;
		}
		seen.keySet().retainAll(players.stream().map(ServerPlayer::getUUID).toList());
		for (ServerPlayer p : players) moved(p);
		Map<ServerLevel, String> frames = new HashMap<>();
		for (Remote r : massifs) frames.computeIfAbsent(r.level(), l -> frame(l, players));
		// After the frames: a skin that comes meanwhile is sent before it is named.
		List<Skin> skins = new ArrayList<>();
		for (Seen s : seen.values()) if (s.skin.png != null) skins.add(s.skin);
		for (Remote r : massifs) r.players(frames.get(r.level()), skins);
	}

	/** How their legs swing and their body turns since the last tick, as {@code LivingEntity} has it in the game. */
	private static void moved(ServerPlayer p) {
		Seen s = seen.get(p.getUUID());
		if (s == null) {
			seen.put(p.getUUID(), s = new Seen());
			s.x = p.getX();
			s.z = p.getZ();
			s.body = p.getYRot();
		}
		String textures = p.getGameProfile().properties().get("textures").stream().findFirst().map(Property::value).orElse("");
		if (s.skin == null || !s.skin.textures.equals(textures)) s.skin = new Skin(textures);
		double dx = p.getX() - s.x, dz = p.getZ() - s.z;
		s.x = p.getX();
		s.z = p.getZ();
		float far = p.isPassenger() ? 0 : (float) Math.sqrt(dx * dx + dz * dz);
		s.speed += (Math.min(far * 4, 1) - s.speed) * 0.4f;
		s.position += s.speed;
		float to = s.body;
		if (far > 0.05f) {
			to = (float) Math.toDegrees(Math.atan2(dz, dx)) - 90;
			// Backwards, the body still faces the way they look.
			if (Math.abs(Mth.wrapDegrees(p.getYRot() - to)) > 95) to -= 180;
		}
		s.body += Mth.wrapDegrees(to - s.body) * 0.3f;
		float off = Mth.wrapDegrees(p.getYRot() - s.body);
		if (Math.abs(off) > 50) s.body += off - Math.signum(off) * 50;
		s.body = Mth.wrapDegrees(s.body);
	}

	/** The players in {@code level} who can be seen, as {@code game_players} reads them. */
	private static String frame(ServerLevel level, List<ServerPlayer> players) {
		JsonArray list = new JsonArray();
		for (ServerPlayer p : players) {
			if (p.level() != level || p.isInvisible() || p.isSpectator() || !p.isAlive()) continue;
			Seen s = seen.get(p.getUUID());
			Direction bed = p.hasPose(Pose.SLEEPING) ? p.getBedOrientation() : null;
			int parts = 0;
			for (PlayerModelPart part : PlayerModelPart.values()) if (p.isModelPartShown(part)) parts |= part.getMask();
			JsonObject o = new JsonObject();
			o.addProperty("name", p.getPlainTextName());
			o.addProperty("skin", s.skin.png != null ? s.skin.name : "");
			o.addProperty("slim", s.skin.slim);
			o.addProperty("parts", parts);
			o.add("at", numbers(p.getX(), p.getY(), p.getZ()));
			o.addProperty("scale", p.getScale());
			o.add("turned", numbers(bed != null ? bed.toYRot() : s.body, Mth.wrapDegrees(p.getYRot()), p.getXRot()));
			o.add("walk", numbers(s.position, s.speed));
			o.addProperty("pose", bed != null ? "lie" : p.isFallFlying() ? "glide" : p.isVisuallySwimming() ? p.isInWater() ? "swim" : "crawl" : p.isPassenger() ? "sit" : p.isCrouching() ? "crouch" : "stand");
			list.add(o);
		}
		JsonObject o = new JsonObject();
		o.addProperty("t", "players");
		o.addProperty("dimension", level.dimension().identifier().getPath());
		o.add("players", list);
		return o.toString();
	}

	private static JsonArray numbers(double... of) {
		JsonArray a = new JsonArray();
		for (double d : of) a.add(Math.round(d * 1000) / 1000.0);
		return a;
	}
}
