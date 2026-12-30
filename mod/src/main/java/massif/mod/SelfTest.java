package massif.mod;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.mojang.authlib.GameProfile;
import massif.mod.mixin.ServerConnectionListenerAccess;
import net.minecraft.client.Minecraft;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.NbtOps;
import net.minecraft.network.chat.ComponentSerialization;
import net.minecraft.network.chat.contents.TranslatableContents;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.players.NameAndId;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.levelgen.Heightmap;

import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.Signature;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HexFormat;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.function.BooleanSupplier;

/**
 * {@code -Dmassif.selftest}: the game asks a server for its land ({@link #client}); and a server tries the mod's server side by itself, on any version and loader, then stops.
 * A player nobody plays sends what a game sends (refused, then as an operator the land, a change written, undone and
 * redone, Sync, a player denied) and what the server answers is checked. The log says PASSED, or what failed and
 * the server ends with status 1.
 */
final class SelfTest {
	static final boolean ON = System.getProperty("massif.selftest") != null;
	/** A step that is not done by then has failed: a minute. */
	private static final int PATIENCE = 1200;

	private record Step(String name, Runnable act, BooleanSupplier done) {}

	private static final List<Step> steps = new ArrayList<>();
	/** What the server sent the player since the step began. */
	private static final List<CompoundTag> heard = new ArrayList<>();
	private static int at, waited;

	private static boolean asked;

	private SelfTest() {}

	/**
	 * In the game, in the world the server's self-test left: the land is asked for and must come back, over the
	 * loader's own network. The message asked with is made large, so that both ways carry one too big for a packet.
	 */
	static void client(Minecraft mc) {
		if (!mc.isGameLoadFinished()) return;
		if (++waited > PATIENCE * 2) {
			MassifServer.LOG.error("Massif selftest: CLIENT FAILED, {}", asked ? "no land came" : "no world with the mod was joined");
			Runtime.getRuntime().halt(1);
		}
		if (mc.player == null || asked || !Net.served.getAsBoolean()) return;
		CompoundTag m = Net.op("area");
		m.putByteArray("padding", new byte[100_000]);
		Net.toServer.accept(new Net.ToServer(m));
		asked = true;
	}

	static void heard(Minecraft mc, CompoundTag m) {
		if (!asked || !m.getStringOr("op", "").equals("chunks") || m.getListOrEmpty("chunks").isEmpty()) return;
		MassifServer.LOG.info("Massif selftest: CLIENT PASSED, {} chunks came", m.getListOrEmpty("chunks").size());
		asked = false;
		waited = Integer.MIN_VALUE;
		mc.stop();
	}

	static void tick(MinecraftServer server) {
		if (at < 0) return;
		try {
			if (steps.isEmpty()) plan(server);
			Step step = steps.get(at);
			if (waited++ == 0) {
				heard.clear();
				step.act.run();
			} else if (step.done.getAsBoolean()) {
				MassifServer.LOG.info("Massif selftest: {}", step.name);
				waited = 0;
				if (++at == steps.size()) {
					at = -1;
					MassifServer.LOG.info("Massif selftest: PASSED");
					server.halt(false);
				}
			} else if (waited > PATIENCE) {
				throw new AssertionError("never done; heard " + heard.stream().map(SelfTest::brief).toList());
			}
		} catch (Throwable e) {
			MassifServer.LOG.error("Massif selftest: FAILED at {}", at < steps.size() && at >= 0 ? steps.get(at).name : "the start", e);
			Runtime.getRuntime().halt(1);
		}
	}

	private static void plan(MinecraftServer server) {
		ServerLevel level = server.overworld();
		ServerPlayer p = new ServerPlayer(server, level, new GameProfile(new UUID(1, 2), "SelfTest"), ClientInformation.createDefault());
		NameAndId who = new NameAndId(p.getUUID(), "SelfTest");
		level.getChunk(0, 0);
		int y = level.getHeight(Heightmap.Types.WORLD_SURFACE, 8, 8);
		BlockPos foot = new BlockPos(8, y, 8), beside = foot.east(3);
		p.setPos(foot.getX(), foot.getY(), foot.getZ());
		// Facing east, the way it walks: a new player faces anywhere, and the body turns no farther than the head lets it.
		p.setYRot(-90);
		p.setYHeadRot(-90);
		Net.modded = q -> q == p;
		Net.toClient = (q, m) -> heard.add(m.body());
		MassifServer.online = s -> List.of(p);
		long[] seq = {0};

		steps.add(new Step("a player who is no operator is refused",
			() -> send(p, "area", m -> {}),
			() -> said("massif.status.denied")));
		steps.add(new Step("an operator gets the land",
			() -> {
				server.getPlayerList().op(who);
				send(p, "area", m -> {});
			},
			() -> {
				for (CompoundTag m : List.copyOf(heard)) {
					if (!m.getStringOr("op", "").equals("chunks")) continue;
					heard.remove(m);
					seq[0] = m.getLongOr("seq", 0);
					if (m.getListOrEmpty("chunks").isEmpty() && m.getIntOr("sent", 0) == 0) throw new AssertionError("no land sent");
					if (m.getIntOr("sent", 0) >= m.getIntOr("total", 1)) return true;
					send(p, "more", more -> more.putLong("seq", seq[0]));
				}
				return false;
			}));
		steps.add(new Step("a change of Massif's is written and logged",
			() -> send(p, "write", m -> {
				write(m, seq[0], 1, foot, 5, Blocks.GOLD_BLOCK);
				PalettedContainerFactory factory = PalettedContainerFactory.create(server.registryAccess());
				var desert = server.registryAccess().lookupOrThrow(Registries.BIOME).getOrThrow(Biomes.DESERT);
				var section = factory.createForBiomes();
				//? if >=26.4 {
				/*// One a block, but for a layer away from the feet.
				for (int i = 0; i < 4096; i++) if (i >> 8 != (foot.getY() & 15 ^ 8)) section.getAndSetUnchecked(i & 15, i >> 8, i >> 4 & 15, desert);
				*///?} else {
				for (int i = 0; i < 64; i++) section.getAndSetUnchecked(i & 3, i >> 4, i >> 2 & 3, desert);
				//?}
				CompoundTag b = new CompoundTag();
				b.putLong("chunk", ChunkPos.pack(foot));
				b.putInt("y", SectionPos.blockToSectionCoord(foot.getY()));
				b.put("biomes", factory.biomeContainerCodec().encodeStart(NbtOps.INSTANCE, section).getOrThrow());
				ListTag biomes = new ListTag();
				biomes.add(b);
				m.put("biomes", biomes);
			}),
			() -> {
				if (MassifServer.journal.log.isEmpty()) return false;
				Journal.Entry e = MassifServer.journal.log.getLast();
				if (e.blocks != 5 || e.chunks != 1) throw new AssertionError("logged " + e.blocks + " blocks, " + e.chunks + " chunks of biomes");
				check(level.getBlockState(foot.above(4)).is(Blocks.GOLD_BLOCK), "no gold");
				check(level.getBiome(foot).is(Biomes.DESERT), "no desert");
				return true;
			}));
		steps.add(new Step("undone",
			() -> send(p, "undo", m -> {}),
			() -> level.getBlockState(foot).isAir() && level.getBlockState(foot.above(4)).isAir() && !level.getBiome(foot).is(Biomes.DESERT)));
		steps.add(new Step("redone",
			() -> send(p, "redo", m -> {}),
			() -> level.getBlockState(foot.above(4)).is(Blocks.GOLD_BLOCK) && level.getBiome(foot).is(Biomes.DESERT)));
		steps.add(new Step("Sync sends back what changes in the world",
			() -> {
				send(p, "sync", m -> m.putBoolean("on", true));
				level.setBlock(beside, Blocks.STONE.defaultBlockState(), Block.UPDATE_ALL);
			},
			() -> heard.stream().anyMatch(m -> m.getStringOr("op", "").equals("synced") && !m.getListOrEmpty("chunks").isEmpty())));
		ServerPlayer other = new ServerPlayer(server, level, new GameProfile(new UUID(3, 4), "Other"), ClientInformation.createDefault());
		other.setPos(foot.getX(), foot.getY(), foot.getZ());
		steps.add(new Step("another player sees where Massif looks in 3D, and the guest of its session",
			() -> {
				Net.modded = q -> q == p || q == other;
				Net.toClient = (q, m) -> {
					if (q == other) heard.add(m.body());
				};
				MassifServer.online = s -> List.of(p, other);
				Link.View view = new Link.View(new double[] {1, 90, 2}, new double[] {3, 64, 4}, null, 0, null, new double[] {5, 64, 6}, new double[] {0.5, 0.25});
				send(p, "view", m -> Remote.tell(m, view));
				MassifServer.receive(p, Link.told(List.of(new Link.Mate("Test 2", 0xFF8C42, view))));
			},
			() -> looks("SelfTest", 9) && looks("Test 2", 9)));
		steps.add(new Step("the guest gone, no longer",
			() -> MassifServer.receive(p, Link.told(List.of())),
			() -> {
				if (!looks("", 0)) return false;
				Net.modded = q -> q == p;
				Net.toClient = (q, m) -> heard.add(m.body());
				MassifServer.online = s -> List.of(p);
				return true;
			}));
		steps.add(new Step("a player denied changes nothing",
			() -> {
				send(p, "permit", m -> {
					m.putString("player", p.getUUID().toString());
					m.putInt("allowed", 0);
				});
				server.getPlayerList().deop(who);
				send(p, "write", m -> write(m, seq[0], 2, beside.above(), 1, Blocks.LAPIS_BLOCK));
			},
			() -> {
				if (!said("massif.status.denied")) return false;
				check(level.getBlockState(beside.above()).isAir(), "a player denied changed the world");
				check(MassifServer.journal.log.size() == 1, "a player denied changed the log");
				return true;
			}));
		List<JsonObject> told = new CopyOnWriteArrayList<>();
		steps.add(new Step("a Massif joined through the port sees the players walk",
			() -> join(((InetSocketAddress) ((ServerConnectionListenerAccess) server.getConnection()).massif$channels().getFirst().channel().localAddress()).getPort(), told),
			() -> {
				for (Remote r : Remote.waiting()) r.allow(false, "SelfTest");
				p.setPos(p.getX() + 0.2, p.getY(), p.getZ());
				for (JsonObject o : told) {
					if (!o.get("t").getAsString().equals("players") || o.getAsJsonArray("players").isEmpty()) continue;
					JsonObject seen = o.getAsJsonArray("players").get(0).getAsJsonObject();
					if (seen.getAsJsonArray("walk").get(1).getAsFloat() < 0.5f) continue;
					MassifServer.LOG.info("Massif selftest: told {}", o);
					check(seen.get("name").getAsString().equals("SelfTest") && seen.getAsJsonArray("at").get(0).getAsDouble() > foot.getX(), "not where the player is");
					// East, as they walk, as far as the head lets the body turn from it.
					check(seen.getAsJsonArray("turned").get(0).getAsFloat() < -10, "the body not turned the way they walk");
					return true;
				}
				return false;
			}));
	}

	/** A Massif's side of a connection to the server's port: proves a key of its own, then keeps what it is told. */
	private static void join(int port, List<JsonObject> told) {
		Thread.ofPlatform().daemon().name("Massif selftest's Massif").start(() -> {
			try (Socket s = new Socket(InetAddress.getLoopbackAddress(), port)) {
				InputStream in = s.getInputStream();
				OutputStream out = s.getOutputStream();
				out.write(Remote.MAGIC);
				in.readNBytes(Remote.MAGIC.length);
				KeyPair key = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
				while (true) {
					byte[] size = in.readNBytes(4);
					if (size.length < 4) return;
					byte[] frame = in.readNBytes(ByteBuffer.wrap(size).order(ByteOrder.LITTLE_ENDIAN).getInt());
					if (frame[0] != Remote.JSON) continue;
					JsonObject o = JsonParser.parseString(new String(frame, 1, frame.length - 1, StandardCharsets.UTF_8)).getAsJsonObject();
					told.add(o);
					if (!o.get("t").getAsString().equals("prove")) continue;
					Signature proof = Signature.getInstance("Ed25519");
					proof.initSign(key.getPrivate());
					proof.update(("massif-server:" + o.get("challenge").getAsString()).getBytes(StandardCharsets.UTF_8));
					byte[] spki = key.getPublic().getEncoded();
					JsonObject hello = new JsonObject();
					hello.addProperty("t", "hello");
					hello.addProperty("name", "Watcher");
					hello.addProperty("key", HexFormat.of().formatHex(Arrays.copyOfRange(spki, spki.length - 32, spki.length)));
					hello.addProperty("proof", HexFormat.of().formatHex(proof.sign()));
					hello.addProperty("whole", false);
					hello.addProperty("radius", 2);
					byte[] body = hello.toString().getBytes(StandardCharsets.UTF_8);
					out.write(ByteBuffer.allocate(5 + body.length).order(ByteOrder.LITTLE_ENDIAN).putInt(body.length + 1).put((byte) Remote.JSON).put(body).array());
				}
			} catch (Exception e) {
				MassifServer.LOG.error("Massif selftest: the Massif joined through the port", e);
			}
		});
	}

	private static void send(ServerPlayer p, String op, java.util.function.Consumer<CompoundTag> with) {
		CompoundTag m = Net.op(op);
		with.accept(m);
		MassifServer.receive(p, m);
	}

	/** A whole change: a column of {@code n} blocks. */
	private static void write(CompoundTag m, long seq, long send, BlockPos foot, int n, Block block) {
		long[] pos = new long[n];
		int[] states = new int[n];
		for (int i = 0; i < n; i++) {
			pos[i] = foot.above(i).asLong();
			states[i] = Block.getId(block.defaultBlockState());
		}
		m.putLong("seq", seq);
		m.putLong("n", send);
		m.putBoolean("first", true);
		m.putBoolean("more", false);
		m.putLongArray("pos", pos);
		m.putIntArray("states", states);
	}

	/** The server passed on where {@code name} looks, in {@code numbers} numbers. */
	private static boolean looks(String name, int numbers) {
		return heard.stream().anyMatch(m -> m.getStringOr("op", "").equals("eye") && m.getStringOr("name", "?").equals(name) && m.getIntArray("view").orElse(new int[1]).length == numbers);
	}

	private static boolean said(String key) {
		return heard.stream().anyMatch(m -> m.get("said") != null && ComponentSerialization.CODEC.parse(NbtOps.INSTANCE, m.get("said")).result()
			.map(c -> c.getContents() instanceof TranslatableContents t && t.getKey().equals(key)).orElse(false));
	}

	private static String brief(CompoundTag m) {
		return m.getStringOr("op", "?") + (m.get("said") != null ? " " + m.get("said") : "");
	}

	private static void check(boolean ok, String otherwise) {
		if (!ok) throw new AssertionError(otherwise);
	}
}
